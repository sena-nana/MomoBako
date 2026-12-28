//! 动图：看图页打开就放、能停在一帧，列表里指针移上去才放。
//!
//! 最多同时开着两段：看图页的一段和指针底下那张卡片的一段。换了素材、离开预览、切到别的面板时看图页的
//! 放掉；窗口看不见时两段都停着不解。帧从 `session.rs` 的解码线程来，播放头在 `play.rs`，画面由宿主写进
//! 纹理（`frame_host.rs`），画面上的控制和卡片上会动的那一层在 `view.rs`。
//!
//! 文件要改名、移动或删除时，还占着文件的一段先放开（[`yield_files`]），变更有了结果再开。

use std::sync::Arc;

use super::files::{DisplayMode, FileContext, FileRow};
use super::inspect_view::{draws_image, list_fact_row};
use super::player::yield_files;
use super::view_part_primary::RouteKey;
use super::{ShellMessage, ShellViewModel, files_view, launch_page};
use crate::backend::services::image_codec::AnimationInfo;
use crate::backend::services::mutsuki_host::HOST_ANIMATED;

mod play;
#[cfg(any(test, feature = "acceptance"))]
pub(super) mod preview;
pub(crate) mod session;
#[cfg(test)]
mod tests;
mod view;

pub(crate) use play::Player;
use session::{Frame, Session, Shared};
#[cfg(test)]
use view::MotionPlace;
pub(super) use view::{CardMotion, card_layer, full_controls, full_narrow, on_picture};

/// 指针在卡片上停这么久才开始放，划过去的不解。
const HOVER_MS: u64 = 120;
/// 解好的帧最多留多少字节：看图页的一段，和卡片上的一段。
const VIEWER_BYTES: usize = 96 * 1024 * 1024;
const CARD_BYTES: usize = 32 * 1024 * 1024;
/// 看图页的画面最长边，和静态预览一样；卡片上的缩到这么大。
const VIEWER_EDGE: u32 = super::PREVIEW_MAX_EDGE;
const CARD_EDGE: u32 = 480;

#[derive(Clone, Debug)]
pub enum MotionMessage {
    /// 第几段打开了：会动的带着帧数和时长，不会动或打不开的没有。
    Opened {
        id: u64,
        info: Option<AnimationInfo>,
    },
    /// 等着的那一帧解好了，或者后面的解不出来。
    Arrived {
        id: u64,
    },
    /// 停住或接着放。
    Toggle,
    /// 往前或往后几帧。
    Step(i32),
    /// 拖进度条，松手以前停在那一帧。
    Scrub(usize),
    Release,
    /// 指针移到或离开一张可能会动的卡片。
    Hover {
        path: String,
        on: bool,
    },
}

pub(crate) fn motion_message(message: MotionMessage) -> ShellMessage {
    ShellMessage::Motion(message)
}

/// 请宿主开一个解码线程。
pub(crate) struct Open {
    pub shared: Arc<Shared>,
    pub repo_id: String,
    pub path: String,
    pub max_edge: u32,
}

impl Clone for Open {
    fn clone(&self) -> Self {
        Self {
            shared: self.shared.clone(),
            repo_id: self.repo_id.clone(),
            path: self.path.clone(),
            max_edge: self.max_edge,
        }
    }
}

impl std::fmt::Debug for Open {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "Open({}, {})", self.shared.id, self.path)
    }
}

/// 开着的一段：先有会话，打开以后才有播放头。
#[derive(Clone, Debug)]
struct Showing {
    repo_id: String,
    path: String,
    session: Session,
    /// 打开了、会动时才有。打开过、不会动的照样留着这一段，免得反复去试。
    player: Option<Player>,
}

/// 指针底下的卡片。
#[derive(Clone, Debug)]
struct Card {
    path: String,
    /// 指针移上来时列表怎么摆。换了摆法，卡片上可能没有会动的那一层，不接着放。
    layout: DisplayMode,
    /// 还要停多久才开始。
    wait_ms: u64,
    showing: Option<Showing>,
}

#[derive(Clone, Debug, Default)]
pub struct MotionState {
    viewer: Option<Showing>,
    card: Option<Card>,
    /// 窗口最小化、被盖住或者收进了托盘。
    hidden: bool,
    last_id: u64,
    opens: Vec<Open>,
    /// 计时器换了帧，要画一次。
    redraw: bool,
}

/// 画面上的控制要画的。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct MotionLook {
    pub playing: bool,
    /// 从 0 数。
    pub index: usize,
    pub total: usize,
}

impl MotionState {
    pub(crate) fn take_opens(&mut self) -> Vec<Open> {
        std::mem::take(&mut self.opens)
    }

    pub(crate) fn take_redraw(&mut self) -> bool {
        std::mem::take(&mut self.redraw)
    }

    /// 窗口看不看得见。看不见时时间不走，解码也歇着。
    pub(crate) fn set_hidden(&mut self, hidden: bool) {
        if self.hidden == hidden {
            return;
        }
        self.hidden = hidden;
        for session in self.sessions() {
            session.rest(hidden);
        }
    }

    fn sessions(&self) -> impl Iterator<Item = &Session> {
        let card = self.card.as_ref().and_then(|card| card.showing.as_ref());
        self.viewer
            .iter()
            .chain(card)
            .map(|showing| &showing.session)
    }

    fn players(&mut self) -> impl Iterator<Item = &mut Player> {
        let card = self.card.as_mut().and_then(|card| card.showing.as_mut());
        let showing = self.viewer.iter_mut().chain(card);
        showing.filter_map(|showing| showing.player.as_mut())
    }

    fn by_id(&mut self, id: u64) -> Option<&mut Showing> {
        let card = self.card.as_mut().and_then(|card| card.showing.as_mut());
        let mut showing = self.viewer.iter_mut().chain(card);
        showing.find(|showing| showing.session.id() == id)
    }

    /// 时间过去了，先记着。
    pub(crate) fn pass_time(&mut self, step_ms: u64) {
        if self.hidden {
            return;
        }
        if let Some(card) = &mut self.card {
            card.wait_ms = card.wait_ms.saturating_sub(step_ms);
        }
        self.players().for_each(|player| player.pass(step_ms));
    }

    pub(crate) fn due_in(&self) -> Option<u64> {
        if self.hidden {
            return None;
        }
        let card = self.card.as_ref();
        let hovering = card
            .filter(|card| card.showing.is_none())
            .map(|card| card.wait_ms);
        let showing = card.and_then(|card| card.showing.as_ref());
        self.viewer
            .iter()
            .chain(showing)
            .filter_map(|showing| showing.player.as_ref()?.due_in())
            .chain(hovering)
            .min()
    }

    fn open(&mut self, repo_id: String, path: String, max_edge: u32, budget: usize) -> Showing {
        self.last_id += 1;
        let session = Session::new(self.last_id, budget);
        session.rest(self.hidden);
        self.opens.push(Open {
            shared: session.shared(),
            repo_id: repo_id.clone(),
            path: path.clone(),
            max_edge,
        });
        Showing {
            repo_id,
            path,
            session,
            player: None,
        }
    }

    /// 文件换了名字或位置：已经整段解好的接着放，不从头来。
    pub(crate) fn follow_moves(&mut self, repo_id: &str, moved: impl Fn(&str) -> Option<String>) {
        let viewer = self
            .viewer
            .as_mut()
            .filter(|viewer| viewer.repo_id == repo_id);
        if let Some(viewer) = viewer
            && let Some(path) = moved(&viewer.path)
        {
            viewer.path = path;
        }
    }

    /// 卡片上的文件换了内容：放掉那一段，指针再移上来按新的放。
    pub(super) fn drop_card(&mut self, replaced: impl Fn(&str) -> bool) {
        self.card.take_if(|card| replaced(&card.path));
    }

    fn player(&self) -> Option<&Player> {
        self.viewer.as_ref()?.player.as_ref()
    }

    /// 看图页的动画。还没打开、不会动时没有。
    pub(crate) fn look(&self) -> Option<MotionLook> {
        let player = self.player()?;
        Some(MotionLook {
            playing: player.playing(),
            index: player.index(),
            total: player.total(),
        })
    }

    /// 看图页这一刻的画面，和认它用的名字。
    pub(crate) fn picture(&self) -> Option<(&Frame, String)> {
        self.player()?.picture()
    }

    /// 卡片上这一刻的画面。
    pub(crate) fn card_picture(&self) -> Option<(&Frame, String)> {
        let showing = self.card.as_ref()?.showing.as_ref()?;
        showing.player.as_ref()?.picture()
    }

    /// 正在放的卡片是哪一张；第一帧解好以前没有。
    pub(crate) fn card_path(&self) -> Option<Arc<str>> {
        self.card_picture()?;
        Some(self.card.as_ref()?.path.as_str().into())
    }

    /// 看图页的动画被用户停住了，左右键一帧一帧走。自己放完的不算，左右键照样换素材。
    pub(crate) fn paused(&self) -> bool {
        self.player().is_some_and(Player::stopped)
    }

    /// 看图页正在放，画面上的控制会自己隐去。
    pub(crate) fn rolling(&self) -> bool {
        self.player()
            .is_some_and(|player| player.playing() && !player.held())
    }
}

/// 归约一条动图消息。
pub(super) fn reduce(model: &mut ShellViewModel, message: MotionMessage) {
    let motion = &mut model.motion;
    match message {
        MotionMessage::Opened { id, info } => {
            // 已经换到别处的不管。
            let Some(showing) = motion.by_id(id) else {
                return;
            };
            showing.player = info.map(|info| Player::new(showing.session.clone(), info));
        }
        MotionMessage::Arrived { id } => {
            if let Some(showing) = motion.by_id(id)
                && let Some(player) = &mut showing.player
            {
                player.advance();
                // 坏得只剩一帧，或者一帧都解不出来：照静态图显示。
                if player.total() <= 1 {
                    showing.player = None;
                }
            }
        }
        MotionMessage::Hover { path, on: true } => {
            motion.card = Some(Card {
                path,
                layout: model.files.layout(),
                wait_ms: HOVER_MS,
                showing: None,
            });
        }
        MotionMessage::Hover { path, on: false } => {
            motion.card.take_if(|card| card.path == path);
        }
        control => {
            let viewer = motion.viewer.as_mut();
            let Some(player) = viewer.and_then(|viewer| viewer.player.as_mut()) else {
                return;
            };
            match control {
                MotionMessage::Toggle => player.toggle(),
                MotionMessage::Step(step) => player.step(step),
                MotionMessage::Scrub(index) => {
                    player.hold(true);
                    player.seek(index);
                }
                MotionMessage::Release => player.hold(false),
                _ => unreachable!("别的消息前面已经处理"),
            }
        }
    }
}

/// 计时器走 `step_ms`：到点的换帧，指针停够了的打开。
pub(crate) fn tick(model: &mut ShellViewModel, step_ms: u64) {
    model.motion.pass_time(step_ms);
    if model.motion.hidden {
        return;
    }
    let ready = model
        .motion
        .card
        .as_ref()
        .is_some_and(|card| card.showing.is_none() && card.wait_ms == 0);
    if ready {
        open_card(model);
    }
    let moved = model
        .motion
        .players()
        .fold(false, |moved, player| player.advance() || moved);
    model.motion.redraw |= moved;
}

fn open_card(model: &mut ShellViewModel) {
    let repo_id = model.workspace.active_repo_id.clone();
    let changing = model.motion.card.as_ref().zip(repo_id.as_deref());
    if changing.is_some_and(|(card, repo_id)| yield_files::changing(model, repo_id, &card.path)) {
        // 等变更有了结果，指针再移上来才放。
        model.motion.card = None;
        return;
    }
    let motion = &mut model.motion;
    let Some((mut card, repo_id)) = motion.card.take().zip(repo_id) else {
        return;
    };
    card.showing = Some(motion.open(repo_id, card.path.clone(), CARD_EDGE, CARD_BYTES));
    motion.card = Some(card);
}

/// 归约收尾：看图页换了素材就换一段，离开就放掉；列表不在屏幕上、换了摆法、卡片滚走了也放掉它那一段。
pub(super) fn settle(model: &mut ShellViewModel) {
    let wanted = wanted(model);
    // 变更还没有结果：不占文件的照放，占着的已经放开，也不重新开。
    let changing = wanted
        .as_ref()
        .is_some_and(|(repo_id, path)| yield_files::changing(model, repo_id, path));
    let same = |showing: &Showing| {
        wanted
            .as_ref()
            .is_some_and(|(repo_id, path)| *repo_id == showing.repo_id && *path == showing.path)
    };
    if !model.motion.viewer.as_ref().is_some_and(same) {
        model.motion.viewer = None;
        if let Some((repo_id, path)) = wanted.filter(|_| !changing) {
            let showing = model.motion.open(repo_id, path, VIEWER_EDGE, VIEWER_BYTES);
            model.motion.viewer = Some(showing);
        }
    }
    let card = model.motion.card.as_ref();
    if card.is_some_and(|card| {
        card.layout != model.files.layout() || !card_on_screen(model, &card.path)
    }) {
        model.motion.card = None;
    }
}

/// 放开受变更影响、还占着文件的几段，等线程把文件关上。整段已经解好的不占文件，不用管。
pub(super) fn let_go(model: &mut ShellViewModel) {
    let holding = |showing: &Showing| {
        showing.session.holds_file()
            && yield_files::changing(model, &showing.repo_id, &showing.path)
    };
    let card = model.motion.card.as_ref();
    let viewer = model.motion.viewer.as_ref().is_some_and(holding);
    let card = card
        .and_then(|card| card.showing.as_ref())
        .is_some_and(holding);
    let viewer = viewer.then(|| model.motion.viewer.take()).flatten();
    let card = card.then(|| model.motion.card.take()).flatten();
    for showing in viewer.into_iter().chain(card.and_then(|card| card.showing)) {
        if !showing.session.close(yield_files::CLOSE_LIMIT) {
            eprintln!("Nana 动图的文件还没关上，变更可能会失败：{}", showing.path);
        }
    }
}

/// 看图页该放哪一张：画面已经解出来、由宿主画的图片，而且可能会动。
fn wanted(model: &ShellViewModel) -> Option<(String, String)> {
    if !files_view::preview_on_screen(model)
        || launch_page::staged(model)
        || model.inspect.preview_pixels.is_none()
        || !draws_image(model)
    {
        return None;
    }
    let path = model.inspect.open_path()?;
    let counted = list_fact_row(model, path).and_then(|row| frame_count(&row.metadata));
    let (_, extension) = path.rsplit_once('.')?;
    let moves = counted != Some(1) && Formats::of(model).holds(extension);
    moves
        .then(|| Some((model.workspace.active_repo_id.clone()?, path.to_string())))
        .flatten()
}

/// 卡片还在屏幕上：列表露着，它也没有被搜索、滚动或换目录换下去。
fn card_on_screen(model: &ShellViewModel, path: &str) -> bool {
    if files_view::previewing(model) || RouteKey::of(model) != RouteKey::Files {
        return false;
    }
    let rows = model.files.listed_rows(&FileContext::from_model(model));
    let Some(row) = rows.into_iter().find(|row| row.path == path) else {
        return false;
    };
    let slot = row.thumbnail_path.as_deref().map(str::trim);
    match (slot, model.files.mounted_thumbnails()) {
        (Some(slot), Some(mounted)) if !slot.is_empty() => mounted.contains(slot),
        _ => true,
    }
}

/// 元数据里记着的帧数。
pub(super) fn frame_count(
    metadata: &std::collections::BTreeMap<String, serde_json::Value>,
) -> Option<u64> {
    metadata.get("frameCount")?.as_u64()
}

/// 能逐帧解的格式：宿主自己解的几种，加上解码插件声明了的。
pub(super) struct Formats(Vec<String>);

impl Formats {
    pub(super) fn of(model: &ShellViewModel) -> Self {
        let declared = model
            .admin
            .plugins
            .iter()
            .filter(|plugin| plugin.enabled)
            .filter_map(|plugin| {
                let frames = plugin.contributes.get("imageDecoder")?.get("frames")?;
                frames.get("extensions")?.as_array()
            })
            .flatten()
            .filter_map(serde_json::Value::as_str)
            .map(|known| known.trim_start_matches('.').to_ascii_lowercase());
        Self(
            HOST_ANIMATED
                .iter()
                .map(|known| known.to_string())
                .chain(declared)
                .collect(),
        )
    }

    fn holds(&self, extension: &str) -> bool {
        self.0
            .iter()
            .any(|known| known.eq_ignore_ascii_case(extension))
    }

    /// 列表里这一条值得试着放：本地文件，格式能逐帧解，也没有记着只有一帧。
    pub(super) fn plays(&self, row: &FileRow) -> bool {
        row.kind == "file"
            && !row.is_virtual
            && row
                .extension
                .as_deref()
                .is_some_and(|known| self.holds(known.trim_start_matches('.')))
            && frame_count(&row.metadata) != Some(1)
    }
}

/// 列表里记着不止一帧，已经知道会动。
pub(super) fn known_moving(row: &FileRow) -> bool {
    frame_count(&row.metadata).is_some_and(|count| count > 1)
}

/// 右边那一行：「动图，36 帧，每帧 80 毫秒，一直循环」。每帧时长不一时写放一遍多久。
pub(super) fn words(model: &ShellViewModel) -> Option<String> {
    let player = model.motion.player()?;
    let info = &player.info;
    let mut words = vec!["动图".to_string(), format!("{} 帧", player.total())];
    match info.delays.as_slice() {
        [] => {}
        [first, rest @ ..] if rest.iter().all(|delay| delay == first) => {
            words.push(format!("每帧 {first} 毫秒"));
        }
        delays => {
            let total = delays.iter().map(|delay| u64::from(*delay)).sum::<u64>();
            words.push(format!("一遍 {:.1} 秒", total as f64 / 1000.0));
        }
    }
    words.push(match info.plays {
        None => "一直循环".into(),
        Some(plays) => format!("放 {plays} 遍"),
    });
    Some(words.join("，"))
}
