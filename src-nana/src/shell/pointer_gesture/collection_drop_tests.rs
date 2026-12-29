// 拖到侧栏的合集是放进去，拖到侧栏的文件夹是移动，在列表里拖是排先后：三种提示和松手各做什么。

use crate::backend::services::repository::{Collection, OrderChange};
use crate::shell::collections::{CollectionEffect, CollectionMessage, Shelf, collection_message};

/// 侧栏里有文件夹「照片」和合集「投稿候选」，列表里是 a、b、c 三张图。
fn arranging() -> ShellViewModel {
    let mut model = crate::shell::acceptance_scene("live-files-plain");
    let close = || collection_message(CollectionMessage::CloseMenu);
    model.reduce(close());
    let repo_id = model.workspace.active_repo_id.clone().expect("场景有资源库");
    model.sidebar.folders = vec![crate::shell::SidebarFolder {
        path: "照片".into(),
        label: "照片".into(),
        children: Vec::new(),
    }];
    let mut shot = snapshot();
    let file = shot.entries.remove(2);
    shot.repo_id = repo_id.clone();
    shot.entries = ["a.png", "b.png", "c.png"]
        .map(|name| FileBrowserEntry {
            path: name.into(),
            name: name.into(),
            asset_id: Some(format!("id-{name}")),
            ..file.clone()
        })
        .into();
    model.reduce(ShellMessage::FileBrowserLoaded(Ok(shot)));
    model.files.current_path = String::new();
    model.reduce(close());
    let collection = Collection {
        collection_id: "put".into(),
        name: "投稿候选".into(),
        ..Collection::default()
    };
    let shelf = Shelf {
        collections: vec![collection],
        ..Shelf::default()
    };
    model.collections.show(&repo_id, shelf);
    model.collections.take_effects();
    model.files.take_effects();
    model
}

/// 按住 `from` 拖到 `to`，停一帧。
fn drag_to(
    model: &mut ShellViewModel,
    window: &mut ApplicationWindow,
    input: &mut HeadlessInput,
    from: (f32, f32),
    to: (f32, f32),
) {
    pointer(model, window, input, PointerPhase::Down, from.0, from.1);
    pointer(model, window, input, PointerPhase::Move, to.0, to.1);
    prepare_motion(model, window);
}

fn drop_at(
    model: &mut ShellViewModel,
    window: &mut ApplicationWindow,
    input: &mut HeadlessInput,
    to: (f32, f32),
) -> Vec<CollectionEffect> {
    pointer(model, window, input, PointerPhase::Up, to.0, to.1);
    prepare_motion(model, window);
    assert!(!model.input.internal_active);
    assert_eq!(model.input.drop_tip.text, "", "松手以后提示收掉");
    assert!(model.input.drag_pile.looks.is_empty());
    let effects = model.collections.take_effects().into_iter();
    effects
        .filter(|effect| {
            matches!(effect, CollectionEffect::SetMembers(_) | CollectionEffect::Order { .. })
        })
        .collect()
}

#[test]
fn dropping_on_a_collection_keeps_the_file_where_it_is() {
    let mut model = arranging();
    let mut window = mounted(&model);
    let mut input = bind(&mut window);
    let from = row_center(&window, "a.png");
    let to = labeled_center(&window, "投稿候选");
    drag_to(&mut model, &mut window, &mut input, from, to);
    assert_eq!(model.input.drop_tip.text, "放进「投稿候选」，文件还在原来的文件夹");
    assert_eq!(model.input.drop_tip.at, to);
    assert_eq!(model.input.drag_pile.looks.len(), 1);
    assert_eq!(model.input.hover_folder, None);
    let effects = drop_at(&mut model, &mut window, &mut input, to);
    let [CollectionEffect::SetMembers(request)] = effects.as_slice() else {
        panic!("应当放进合集：{effects:?}");
    };
    assert_eq!(request.collection_id, "put");
    assert_eq!(request.add, ["id-a.png"]);
    assert!(request.remove.is_empty());
    let moved = format!("{:?}", model.files.take_effects());
    assert!(!moved.contains("Move {"), "文件不动：{moved}");
}

#[test]
fn dropping_on_a_folder_moves_and_in_the_list_arranges() {
    let mut model = arranging();
    let mut window = mounted(&model);
    let mut input = bind(&mut window);
    let from = row_center(&window, "a.png");
    let to = labeled_center(&window, "照片");
    drag_to(&mut model, &mut window, &mut input, from, to);
    assert_eq!(model.input.drop_tip.text, "移到「照片」");
    assert_eq!(model.input.drop_line.width, 0.0);
    assert!(drop_at(&mut model, &mut window, &mut input, to).is_empty());
    let moved = format!("{:?}", model.files.take_effects());
    assert!(moved.contains("Move {"), "移过去：{moved}");

    let mut model = arranging();
    let mut window = mounted(&model);
    let mut input = bind(&mut window);
    let from = row_center(&window, "c.png");
    let to = row_center(&window, "b.png");
    drag_to(&mut model, &mut window, &mut input, from, to);
    assert_eq!(model.input.drop_tip.text, "排到「b.png」前面，以后按你排的顺序");
    assert!(model.input.drop_line.width > 0.0, "画着会插进去的地方");
    let effects = drop_at(&mut model, &mut window, &mut input, to);
    let [CollectionEffect::Order { change: OrderChange::Arrange(request), .. }] = effects.as_slice()
    else {
        panic!("应当排次序：{effects:?}");
    };
    assert_eq!(request.move_ids, ["id-c.png"]);
    assert_eq!(request.before.as_deref(), Some("id-b.png"));
    assert_eq!(model.input.drop_line.width, 0.0);
    let moved = format!("{:?}", model.files.take_effects());
    assert!(!moved.contains("Move {"), "只排先后：{moved}");
}

/// 停在自己上什么也不说；停在最后一张的下半边、列表空白处是排到最后；按 Escape 或拖丢了不排。
#[test]
fn the_end_of_the_list_and_the_dragged_card_itself() {
    let mut model = arranging();
    let mut window = mounted(&model);
    let mut input = bind(&mut window);
    let from = row_center(&window, "a.png");
    drag_to(&mut model, &mut window, &mut input, from, (from.0 + 12.0, from.1));
    assert_eq!(model.input.drop_tip.text, "");
    let (_, _, last) = targets::cards(&window.document)
        .into_iter()
        .find(|(_, path, _)| path == "c.png")
        .expect("最后一张");
    let low = (last.x + last.width / 2.0, last.y + last.height - 4.0);
    let blank = (low.0, last.y + last.height + 120.0);
    for point in [low, blank] {
        pointer(&mut model, &mut window, &mut input, PointerPhase::Move, point.0, point.1);
        prepare_motion(&mut model, &mut window);
        assert_eq!(model.input.drop_tip.text, "排到最后，以后按你排的顺序");
        assert!(model.input.drop_line.top > last.y + last.height - list_top(&window));
    }
    pointer(&mut model, &mut window, &mut input, PointerPhase::Cancel, blank.0, blank.1);
    prepare_motion(&mut model, &mut window);
    let effects = model.collections.take_effects();
    let arranged = |effect: &CollectionEffect| matches!(effect, CollectionEffect::Order { .. });
    assert!(!effects.iter().any(arranged), "取消了不排");
    assert_eq!(model.input.placing, None);
}

fn list_top(window: &ApplicationWindow) -> f32 {
    targets::browser(&window.document).expect("文件列表").1.y
}
