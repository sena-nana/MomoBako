//! 条件编辑的测试：点开、当场生效、没填好的不生效、「不要」「或」「没写」、打字、取值的问法和过期。

use super::*;
use crate::backend::services::repository::{FacetValue, SearchSort};
use crate::shell::conditions::fields::{COLOR, EXTENSION, RATING, TAGS};
use crate::shell::sidebar::SidebarEffect;
use crate::shell::{FinderMessage, acceptance_scene};

const SIZE: &str = "asset.sizeBytes";
const MB: f64 = 1024.0 * 1024.0;

fn model(items: Vec<Condition>) -> ShellViewModel {
    let mut model = acceptance_scene("live-files-plain");
    model.inspect.criteria.items = items;
    finder::rerun(&mut model);
    model.reduce(ShellMessage::ToggleSidebar);
    model.inspect.take_effects();
    model
}

fn tag(name: &str) -> Condition {
    Condition::field(TAGS, "is", vec![name])
}

fn send(model: &mut ShellViewModel, message: EditorMessage) {
    model.reduce(super::message(message));
}

fn edit(model: &mut ShellViewModel, path: &[usize]) {
    send(
        model,
        EditorMessage::Edit {
            place: Place::Search,
            path: path.to_vec(),
        },
    );
}

fn add(model: &mut ShellViewModel, field: &str) {
    send(
        model,
        EditorMessage::Add {
            place: Place::Search,
            field: field.into(),
        },
    );
}

fn applied(model: &ShellViewModel) -> &[Condition] {
    &model.inspect.criteria.items
}

fn state(model: &ShellViewModel) -> &Editing {
    model.conditions.editing.as_ref().expect("正在改")
}

/// 最后一次问取值。
fn asked(model: &mut ShellViewModel) -> Option<(u64, FieldProfileRequest)> {
    let effects = model.inspect.take_effects().into_iter().rev();
    effects.into_iter().find_map(|effect| match effect {
        InspectEffect::LoadFieldProfile {
            generation,
            request,
        } => Some((generation, request)),
        _ => None,
    })
}

fn profile(field: &str, values: &[&str]) -> FieldProfile {
    FieldProfile {
        repo_id: "repo".into(),
        field: field.into(),
        total: values.len(),
        values: values
            .iter()
            .map(|value| FacetValue {
                value: value.to_string(),
                count: 1,
            })
            .collect(),
        distinct: values.len(),
        missing: 0,
        spread: None,
    }
}

/// 新加一条先空着：不算条件，不重查；填好才生效，清空又不算。
#[test]
fn a_new_condition_counts_once_it_is_filled_in() {
    let mut model = model(vec![tag("甲")]);
    add(&mut model, EXTENSION);
    assert_eq!(state(&model).path, [1]);
    assert_eq!(applied(&model), [tag("甲")]);
    assert_eq!(items(&model, &Place::Search).len(), 2, "空着的也占一枚");
    send(&mut model, EditorMessage::Toggle("png".into()));
    send(&mut model, EditorMessage::Toggle("PSD".into()));
    let formats = Condition::field(EXTENSION, "is", vec!["png", "PSD"]);
    assert_eq!(applied(&model), [tag("甲"), formats]);
    send(&mut model, EditorMessage::Toggle("PNG".into()));
    send(&mut model, EditorMessage::Toggle("psd".into()));
    assert_eq!(applied(&model), [tag("甲")]);
    assert!(model.conditions.editing.is_some(), "浮层还开着");
    send(&mut model, EditorMessage::Close);
    assert_eq!(items(&model, &Place::Search), [tag("甲")]);
}

/// 「不要」「没写」和换回来。
#[test]
fn a_condition_can_be_turned_around() {
    let mut model = model(vec![tag("甲")]);
    edit(&mut model, &[0]);
    send(&mut model, EditorMessage::Want(Wanted::No));
    assert_eq!(applied(&model), [Condition::none([tag("甲")])]);
    assert_eq!(state(&model).wanted(), Wanted::No);
    send(&mut model, EditorMessage::Toggle("甲".into()));
    assert!(applied(&model).is_empty());
    send(&mut model, EditorMessage::Want(Wanted::Missing));
    assert_eq!(
        applied(&model),
        [Condition::field(TAGS, "empty", Value::Null)]
    );
    send(&mut model, EditorMessage::Toggle("乙".into()));
    assert_eq!(applied(&model), [tag("乙")], "挑了一个就不再是没写");
}

/// 和旁边一条合成「或」，再拿出来。
#[test]
fn two_conditions_can_share_an_or() {
    let mut model = model(vec![tag("甲"), tag("乙"), tag("丙")]);
    edit(&mut model, &[1]);
    send(&mut model, EditorMessage::Either);
    assert_eq!(
        applied(&model),
        [Condition::any([tag("甲"), tag("乙")]), tag("丙")]
    );
    assert_eq!(
        state(&model).leaf().map(fields::values),
        Some(vec!["乙".into()])
    );
    send(&mut model, EditorMessage::Also);
    assert_eq!(applied(&model).len(), 3);
    send(&mut model, EditorMessage::Remove);
    assert_eq!(applied(&model).len(), 2);
    assert!(!applied(&model).contains(&tag("乙")));
    assert!(model.conditions.editing.is_none());
}

/// 打字打完才算数；看不懂的说明白；两头写反了换过来；没打字离开输入框不改。
#[test]
fn typed_ends_apply_when_finished() {
    let exact = Condition::field(SIZE, "gte", json!(5_555_555));
    let mut model = model(vec![exact.clone()]);
    edit(&mut model, &[0]);
    send(&mut model, EditorMessage::CommitRange);
    assert_eq!(applied(&model), [exact.clone()], "显示的数四舍五入过");
    send(&mut model, EditorMessage::SetFrom("二十".into()));
    assert_eq!(applied(&model), [exact.clone()]);
    send(&mut model, EditorMessage::CommitRange);
    assert!(!state(&model).wrong.is_empty());
    assert_eq!(applied(&model), [exact]);
    send(&mut model, EditorMessage::SetFrom("20".into()));
    send(&mut model, EditorMessage::SetTo("5 MB".into()));
    send(&mut model, EditorMessage::Close);
    let Condition::Field(leaf) = &applied(&model)[0] else {
        panic!("一条")
    };
    assert_eq!(fields::bounds(leaf), (json!(5.0 * MB), json!(20.0 * MB)));
    send(&mut model, EditorMessage::CommitRange);
    assert!(model.conditions.editing.is_none(), "晚到的提交不算");
}

/// 问取值时不算正在改的这一条，别的条件和文件夹都算；换一条就重问，旧的答复不要。
#[test]
fn values_are_counted_without_the_condition_itself() {
    let mut model = model(vec![tag("甲"), Condition::field(RATING, "gte", json!(3.0))]);
    model.inspect.search_ui.filter.scope.path = "角色".into();
    edit(&mut model, &[0]);
    let (old, request) = asked(&mut model).expect("问标签");
    assert_eq!(request.field, TAGS);
    let scope = format!("{:?}", request.scope.condition);
    assert!(scope.contains("角色") && scope.contains(RATING) && !scope.contains("甲"));
    edit(&mut model, &[1]);
    let (generation, request) = asked(&mut model).expect("问评分");
    assert_eq!(request.field, RATING);
    for (generation, result) in [
        (old, Ok(profile(TAGS, &["甲"]))),
        (generation, Err("数据库忙".to_string())),
    ] {
        send(&mut model, EditorMessage::Loaded { generation, result });
    }
    assert!(state(&model).profile.is_none());
    assert_eq!(state(&model).error, "数据库忙");
    assert!(asked(&mut model).is_none(), "失败以后不自己反复试");
    send(&mut model, EditorMessage::Retry);
    assert!(asked(&mut model).is_some() && state(&model).error.is_empty());
}

/// 条件在别处变了，或者看不到它了，浮层就收起。点开时搜索面板让开。
#[test]
fn the_editor_leaves_with_its_condition() {
    let mut model = model(vec![tag("甲")]);
    model.reduce(ShellMessage::Finder(FinderMessage::OpenMore));
    edit(&mut model, &[0]);
    assert!(!model.inspect.filter_bar_open && !model.inspect.search_ui.finder.open);
    model.reduce(ShellMessage::Inspect(
        crate::shell::InspectMessage::ToggleValue {
            field: COLOR.into(),
            value: "红色".into(),
        },
    ));
    assert!(model.conditions.editing.is_none());
    edit(&mut model, &[7]);
    assert!(model.conditions.editing.is_none(), "没有这一条");
}

/// 智能文件夹里改的马上存，搜索框的条件不受影响。
#[test]
fn a_smart_folder_saves_as_it_changes() {
    let mut model = model(Vec::new());
    let repo_id = model.workspace.active_repo_id.clone().expect("资源库");
    let folder = crate::shell::sidebar::SidebarSmartFolder {
        id: "参考".into(),
        parent_id: None,
        name: "参考".into(),
        query: crate::backend::services::repository::EntryQuery {
            sort: vec![SearchSort {
                field: "rating".into(),
                direction: "desc".into(),
            }],
            ..Default::default()
        },
        inherits: true,
        detached_by_upgrade: false,
        children: Vec::new(),
    };
    model
        .sidebar
        .apply_smart_folders(&repo_id, Ok(vec![folder]));
    model.reduce(ShellMessage::Sidebar(
        crate::shell::SidebarMessage::OpenSmartFolder("参考".into()),
    ));
    model.sidebar.take_effects();
    let place = Place::Smart("参考".into());
    send(
        &mut model,
        EditorMessage::Add {
            place,
            field: TAGS.into(),
        },
    );
    send(&mut model, EditorMessage::Toggle("甲".into()));
    let saved = model.sidebar.take_effects().into_iter();
    let saved = saved.into_iter().find_map(|effect| match effect {
        SidebarEffect::SaveSmartQuery(request) => Some(request),
        _ => None,
    });
    let saved = saved.expect("存条件");
    assert_eq!(saved.query.condition, Condition::all([tag("甲")]));
    assert_eq!(saved.query.sort.len(), 1, "顺序不动");
    assert!(applied(&model).is_empty());
    model.reduce(ShellMessage::SetWorkspacePanel(WorkspacePanel::Files));
    assert!(model.conditions.editing.is_none());
}

/// 更新的版本才有的比较没有值也留着；只改了一头时，另一头的精确值不动。
#[test]
fn what_was_not_edited_stays_as_it_was() {
    let newer = Condition::field("rating", "isPrime", Value::Null);
    let size = Condition::field("asset.sizeBytes", "between", json!([1_234_567, 9_876_543]));
    let mut model = model(vec![newer.clone(), size]);
    edit(&mut model, &[1]);
    send(&mut model, EditorMessage::SetTo("20 MB".into()));
    send(&mut model, EditorMessage::CommitRange);
    let wanted = json!([1_234_567, 20.0 * 1_048_576.0]);
    assert_eq!(
        applied(&model),
        [
            newer,
            Condition::field("asset.sizeBytes", "between", wanted)
        ]
    );
}

/// 打了一半直接点另一条，打的字也算数。
#[test]
fn half_typed_text_counts_when_another_condition_is_opened() {
    let name = Condition::field("asset.name", "contains", "旧");
    let mut model = model(vec![name, tag("甲")]);
    edit(&mut model, &[0]);
    send(&mut model, EditorMessage::SetText("新".into()));
    edit(&mut model, &[1]);
    assert_eq!(
        applied(&model)[0],
        Condition::field("asset.name", "contains", "新")
    );
}
