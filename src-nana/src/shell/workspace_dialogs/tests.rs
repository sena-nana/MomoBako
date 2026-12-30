//! 文件页对话框投影的单测：取值、同一状态两次投影相等，以及哪些消息改投影、哪些不改。

use super::TextDialogView;
use crate::shell::files::FileDialog;
use crate::shell::{ShellMessage, ShellViewModel};

fn scene(name: &str) -> ShellViewModel {
    crate::shell::acceptance_scene(name)
}

/// 不改文件页对话框的消息：播放音量和标题栏搜索。
fn unrelated(model: &mut ShellViewModel) {
    model.reduce(ShellMessage::Player(
        crate::shell::player::PlayerMessage::SetVolume(0.2),
    ));
    model.reduce(ShellMessage::Inspect(
        crate::shell::InspectMessage::ToggleFacetValues("封面".into()),
    ));
}

#[test]
fn text_dialog_projection_follows_the_dialog_kind_and_the_file_service() {
    let mut model = scene("copy-dialog");
    let view = TextDialogView::project(&model).expect("复制对话框开着");
    assert_eq!(
        (view.title.as_str(), view.submit.as_str(), view.busy),
        ("复制到文件夹", "复制", false)
    );
    assert_eq!(
        TextDialogView::project(&model),
        Some(view.clone()),
        "同一状态的投影相等"
    );
    unrelated(&mut model);
    assert_eq!(
        TextDialogView::project(&model),
        Some(view),
        "无关消息不该改投影"
    );

    model.files.mutating = true;
    let busy = TextDialogView::project(&model).expect("复制对话框开着");
    assert_eq!((busy.submit.as_str(), busy.busy), ("处理中...", true));

    model.files.mutating = false;
    model.files.eagle_mode = "move".into();
    model.files.dialog = FileDialog::ImportEagle;
    assert_eq!(
        TextDialogView::project(&model).map(|view| view.title),
        Some("从 Eagle 剪切导入".to_string())
    );
    model.files.dialog = FileDialog::OrganizePlan;
    assert_eq!(
        TextDialogView::project(&model),
        None,
        "整理的对话框不是文本对话框"
    );
}
