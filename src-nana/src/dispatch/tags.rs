//! 标签的服务调用：读取、看会改掉什么、改颜色和分组走标签服务；改名、合并、删除走后台任务协议，
//! 任务弹层里能看进度、能取消。

use serde_json::json;

use super::task_guard::{TaskHost, spawn_service};
use crate::MomoBakoApplication;
use crate::backend::app::RepositoryTags;
use crate::backend::services::mutsuki_runner::TagRename;
use crate::backend::services::repository::{TagChangeRequest, TagEditResponse, TagSaveRequest};
use crate::shell::ShellMessage;
use crate::shell::tags::change::{ChangeMessage, change_message};
use crate::shell::tags::old_name::{OldNameMessage, old_name_message};
use crate::shell::tags::{TagEdit, TagsEffect, TagsMessage, tags_message};

/// 取走排下的事，逐个派发。
pub(crate) fn effects(app: &mut MomoBakoApplication, context: &impl TaskHost) {
    for effect in app.shell.tags.take_effects() {
        dispatch(app, context, effect);
    }
}

fn dispatch(app: &MomoBakoApplication, context: &impl TaskHost, effect: TagsEffect) {
    match effect {
        TagsEffect::List {
            repo_id,
            generation,
        } => call(
            app,
            context,
            "读取标签",
            move |tags| tags.list_tags(repo_id.clone()),
            move |result| tags_message(TagsMessage::Loaded { generation, result }),
        ),
        TagsEffect::Describe { repo_id, name } => {
            let (of, asked) = (repo_id.clone(), name.clone());
            call(
                app,
                context,
                "读取标签用在哪",
                move |tags| tags.describe_tag(repo_id, name),
                move |result| {
                    tags_message(TagsMessage::Described {
                        repo_id: of.clone(),
                        name: asked.clone(),
                        result,
                    })
                },
            )
        }
        TagsEffect::Preview { request, ask } => call(
            app,
            context,
            "看改标签会动到哪些",
            move |tags| tags.preview_tag_change(request),
            move |result| change_message(ChangeMessage::Previewed { ask, result }),
        ),
        TagsEffect::Resolve { repo_id, name, ask } => call(
            app,
            context,
            "查标签是不是旧名字",
            move |tags| tags.resolve_tag(repo_id, name),
            move |result| old_name_message(OldNameMessage::Resolved { ask, result }),
        ),
        TagsEffect::KeepTyped { repo_id, name, ask } => call(
            app,
            context,
            "留住旧的标签名",
            move |tags| tags.keep_tag(repo_id, name).map(|_| ()),
            move |result| old_name_message(OldNameMessage::Kept { ask, result }),
        ),
        TagsEffect::Edit {
            repo_id,
            edit,
            says,
        } => {
            let of = repo_id.clone();
            call(
                app,
                context,
                "改标签的颜色和分组",
                move |tags| save(tags, repo_id, edit),
                move |result| {
                    tags_message(TagsMessage::Edited {
                        repo_id: of.clone(),
                        says: says.clone(),
                        result,
                    })
                },
            )
        }
        TagsEffect::Run(request) => run(app, context, request),
    }
}

/// 调一次标签服务，失败记日志；`answer` 把结果写成消息。
fn call<T: Send + 'static>(
    app: &MomoBakoApplication,
    context: &impl TaskHost,
    what: &'static str,
    work: impl FnOnce(&RepositoryTags) -> Result<T, String> + Send + 'static,
    answer: impl Fn(Result<T, String>) -> ShellMessage + Clone + Send + 'static,
) {
    let failed = answer.clone();
    spawn_service(
        app.services.as_ref(),
        context,
        what,
        move |error| failed(Err(error)),
        |services| {
            let tags = services.tags.clone();
            move || {
                let result = work(&tags);
                if let Err(error) = &result {
                    momobako_backend::app_log!(
                        "warn",
                        "tags",
                        "callFailed",
                        format!("{what}失败。"),
                        json!({ "error": error })
                    );
                }
                answer(result)
            }
        },
    );
}

/// 改颜色、分组和组。新建组再放进去是两步，编号给后一步：撤掉它标签就回到原来的地方。
fn save(tags: &RepositoryTags, repo_id: String, edit: TagEdit) -> Result<TagEditResponse, String> {
    match edit {
        TagEdit::Save(request) => tags.save_tag(request),
        TagEdit::SaveGroup(request) => tags.save_tag_group(request),
        TagEdit::IntoNewGroup { group, name } => {
            let group_id = tags.save_tag_group(group)?.group_id;
            tags.save_tag(TagSaveRequest {
                repo_id,
                name,
                group_id,
                ..TagSaveRequest::default()
            })
        }
        TagEdit::DeleteGroup(group_id) => tags.delete_tag_group(repo_id, group_id),
        TagEdit::Keep(name) => tags.keep_tag(repo_id, name),
    }
}

/// 改名、合并或删除。
fn run(app: &MomoBakoApplication, context: &impl TaskHost, request: TagChangeRequest) {
    let lost = request.clone();
    let finished = |request, result| change_message(ChangeMessage::Finished { request, result });
    spawn_service(
        app.services.as_ref(),
        context,
        "改标签",
        move |error| finished(lost.clone(), Err(error)),
        |services| {
            let tasks = services.tasks.clone();
            move || {
                let result = tasks
                    .run::<TagRename>(request.clone())
                    .map(|output| output.result);
                finished(request, result)
            }
        },
    );
}
