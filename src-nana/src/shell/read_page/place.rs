//! 看到哪一本的第几页：打开和换卷、翻页、记进度。
//!
//! 记到第几页写在进度的 `positionLabel` 里（「第 48 页」），再打开时从那一页接着看。看到最后一页才算读完：
//! 后端过了百分之九十五就算完成，所以在那以前最多记到差一点点。文字书换了字号页数就变，记的是书里的位置
//! （「第 3 节第 12 段第 40 字」）。

use nana_ui::KeyInput;

use super::spread;
use super::{Book, Layout, ReadMessage, ReadState, Start, read_message, readable, text_book};
use crate::backend::services::repository::ProgressRecordRequest;
use crate::book_text::Place;
use crate::shell::group_list::{self, Beside};
use crate::shell::playback_progress::{self, IN_PROGRESS};
use crate::shell::{ShellMessage, ShellViewModel, page_track};

/// 没到最后一页时最多记到百分之几。
const ALMOST: f64 = 94.0;
/// 连着往下读时离末尾还有几页，就先把下一本列出来。
const AHEAD: usize = 6;
/// 触摸板滚过多少像素翻一开。
const TURN: f32 = 80.0;

/// 正在预览的换了：连着往下读自己换到的下一本接着用，别的重新打开。
pub(super) fn open(model: &mut ShellViewModel) {
    let Some(path) = model.inspect.open_path().map(str::to_string) else {
        return;
    };
    let repo_id = model
        .inspect
        .current_repo_id()
        .or(model.workspace.active_repo_id.as_deref())
        .unwrap_or_default()
        .to_string();
    let series = page_track::scope(model);
    let asset_id = model.inspect.current_asset_id().unwrap_or_default();
    let (asset_id, stamp) = (
        asset_id.to_string(),
        model.inspect.facts.modified_at.clone(),
    );
    let text = text_book(model, &path);
    let state = &mut model.read;
    state.series = series;
    let same = state.repo_id == repo_id && state.book().is_some_and(|book| book.path == path);
    if !same {
        let followed = state.following.take() == Some(path.clone()) && state.repo_id == repo_id;
        let known = state.books.iter().position(|book| book.path == path);
        match known.filter(|_| followed) {
            Some(at) => {
                state.at = at;
                state.note_place();
            }
            None => {
                let start = state.start.take().filter(|start| *start == Start::Last);
                state.close();
                state.repo_id = repo_id;
                state.at = 0;
                state.page = 0;
                state.spot = Default::default();
                state.start = Some(start.unwrap_or(Start::Resume));
                state.place = None;
                push(state, path, String::new(), String::new(), None, text);
            }
        }
        state.stamp.clear();
    }
    let name = group_list::volume_heading(model).map(|(name, _)| name);
    let state = &mut model.read;
    if let Some(name) = name {
        let at = state.at;
        state.books[at].name = name;
    }
    if asset_id.is_empty() {
        return;
    }
    let at = state.at;
    state.books[at].asset_id = asset_id;
    if state.stamp.is_empty() {
        state.stamp = stamp;
    } else if !stamp.is_empty() && state.stamp != stamp {
        // 文件在外面改过，重新打开，还停在这一页。
        let (path, page) = (state.books[at].path.clone(), state.page);
        let asset_id = state.books[at].asset_id.clone();
        let start = state.place.map_or(Start::At(page), Start::Place);
        state.close();
        state.at = 0;
        state.stamp = stamp;
        state.start = Some(start);
        push(state, path, asset_id, String::new(), None, text);
    }
}

/// 接上一本，叫后台列出有哪几页。
fn push(
    state: &mut ReadState,
    path: String,
    asset_id: String,
    name: String,
    thumbnail: Option<String>,
    text: bool,
) {
    let serial = state.next_serial();
    state.effects.push(super::ReadEffect::List {
        book: serial,
        repo_id: state.repo_id.clone(),
        path: path.clone(),
        text,
        retry: false,
    });
    state.books.push(Book {
        id: serial,
        serial,
        path,
        asset_id,
        name,
        thumbnail,
        pages: None,
        outline: Default::default(),
        direction: None,
        text: text.then(Default::default),
    });
}

/// 列好了页、也读到了素材详情，定下从哪一页看起。
pub(super) fn begin(model: &mut ShellViewModel) {
    let state = &model.read;
    let (count, Some(book)) = (state.sizes().len(), state.book()) else {
        return;
    };
    let Some(start) = state
        .start
        .clone()
        .filter(|_| count > 0 && !book.asset_id.is_empty())
    else {
        return;
    };
    let page = match start {
        Start::Resume => match resumed_place(model) {
            Some(place) => return begin_at(&mut model.read, place),
            None => resumed(model, count),
        },
        Start::Last => count - 1,
        Start::At(page) => page.min(count - 1),
        Start::Place(place) => return begin_at(&mut model.read, place),
    };
    let state = &mut model.read;
    state.start = None;
    land(state, page);
}

/// 文字书从这个位置看起。
fn begin_at(state: &mut ReadState, place: Place) {
    state.start = None;
    state.settle_on(place);
    state.scroll_seq += 1;
    state.ended = false;
}

/// 文字书上次看到的位置。
fn resumed_place(model: &ShellViewModel) -> Option<Place> {
    let state = &model.read;
    let book = state.book().filter(|book| book.text.is_some())?;
    let progress = playback_progress::latest(model, &state.repo_id, &book.asset_id)
        .filter(|progress| progress.status == IN_PROGRESS)?;
    Place::parse(progress.position_label.as_deref()?)
}

/// 上次看到的那一页。
fn resumed(model: &ShellViewModel, count: usize) -> usize {
    let state = &model.read;
    let Some(asset_id) = state.book().map(|book| book.asset_id.as_str()) else {
        return 0;
    };
    let Some(progress) = playback_progress::latest(model, &state.repo_id, asset_id)
        .filter(|progress| progress.status == IN_PROGRESS)
    else {
        return 0;
    };
    let label = progress.position_label.as_deref().unwrap_or_default();
    let page = label
        .strip_prefix("第 ")
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|number| number.parse::<usize>().ok());
    // 别处写下的进度没有页，照百分比估。
    let guess = || match state.book().and_then(Book::typeset) {
        Some(set) => set.page_at(progress.percent / 100.0) + 1,
        None => (progress.percent / 100.0 * count as f64).round() as usize,
    };
    page.unwrap_or_else(guess).clamp(1, count) - 1
}

/// 停到这一页，双页时停在这一开的第一页，连着往下读时滚到它的顶上。
fn land(state: &mut ReadState, page: usize) {
    state.page = page;
    state.page = state.showing().0;
    state.spot = super::scroll::spot_of(state, state.page);
    state.scroll_seq += 1;
    state.ended = false;
    state.note_place();
}

/// 到目录里的这一条，收起目录。
pub(super) fn jump(model: &mut ShellViewModel, index: usize) {
    if model.read.outline_open {
        super::open_outline(model, false);
    }
    let state = &mut model.read;
    let outline = state.outline();
    let Some(mark) = outline.get(index) else {
        eprintln!("Nana 目录里没有第 {} 条", index + 1);
        return;
    };
    go(model, mark.page);
    // 连着往下读时停在标题那一行，不是那一页的顶上。
    let state = &mut model.read;
    if let Some(place) = mark.place {
        state.settle_on(place);
    }
}

/// 翻一开。翻过头时换到前后一本。
pub(super) fn step(model: &mut ShellViewModel, step: i32) {
    let state = &model.read;
    if !state.ready() || step == 0 {
        return;
    }
    if step < 0
        && state.way.layout == Layout::Strip
        && let Some(page) = super::scroll::above(state)
    {
        go(model, page);
        return;
    }
    let all = state.spreads();
    let at = spread::spread_at(&all, state.page);
    let next = usize::try_from(at as i64 + i64::from(step.signum())).ok();
    if let Some((page, _)) = next.and_then(|next| all.get(next)).copied() {
        go(model, page);
        return;
    }
    if step > 0 {
        let at = state.at;
        record(model, at, true);
    }
    if page_track::held(model) {
        return;
    }
    let path = model.inspect.open_path().unwrap_or_default().to_string();
    let Some(next) = beside(model, &path, step.signum()) else {
        return;
    };
    group_list::open(model, &next.asset_id);
    // 换过去以后 `open` 看到新的路径，照它定从哪一页看起。
    if step < 0 {
        model.read.start = Some(Start::Last);
    }
}

/// 同一套里前后那一本，要能当书读。
fn beside(model: &ShellViewModel, path: &str, step: i32) -> Option<Beside> {
    group_list::beside(model, path, step).filter(|next| readable(model, &next.extension, true))
}

/// 到这一页。
pub(super) fn go(model: &mut ShellViewModel, page: usize) {
    let state = &mut model.read;
    if !state.ready() {
        return;
    }
    let before = state.page;
    let last = state.sizes().len() - 1;
    land(state, page.min(last));
    if state.page != before {
        let at = state.at;
        record(model, at, false);
    }
}

/// 记下看到第几页。`done` 是整本看完了；连着往下读时，光露出最后一页的开头不算。
pub(super) fn record(model: &mut ShellViewModel, at: usize, done: bool) {
    let state = &model.read;
    let Some(book) = state.books.get(at) else {
        return;
    };
    let count = book.sizes().len();
    if model.acceptance_scene || book.asset_id.is_empty() || count == 0 {
        return;
    }
    let (first, last) = if at == state.at {
        state.showing()
    } else {
        (count - 1, count - 1)
    };
    let finished = done || last + 1 >= count && state.way.layout != Layout::Strip;
    let set = book.typeset();
    let percent = match set {
        Some(set) => f64::from(set.fraction(last + 1)) * 100.0,
        None => (last + 1) as f64 / count as f64 * 100.0,
    };
    let label = || match (set, state.place) {
        (Some(_), Some(place)) => place.label(),
        _ => format!("第 {} 页", first + 1),
    };
    let request = ProgressRecordRequest {
        repo_id: state.repo_id.clone(),
        asset_id: book.asset_id.clone(),
        percent: if finished { 100.0 } else { percent.min(ALMOST) },
        position_ms: None,
        duration_ms: None,
        position_label: (!finished).then(label),
        finished,
    };
    playback_progress::record(model, request);
}

/// 连着往下读：快到末尾时接上下一本。
pub(super) fn reach_on(model: &mut ShellViewModel) {
    let state = &model.read;
    if state.way.layout != Layout::Strip {
        // 别的翻法只有正在看的这一本。
        let state = &mut model.read;
        if state.books.len() > 1 {
            let book = state.books.swap_remove(state.at);
            state.books = vec![book];
            state.at = 0;
        }
        return;
    }
    let Some(last) = state.books.last().filter(|_| state.ready()) else {
        return;
    };
    let near = state.at + 1 == state.books.len() && state.page + AHEAD >= state.sizes().len();
    if !near || last.sizes().is_empty() {
        return;
    }
    if let Some(next) = beside(model, &last.path.clone(), 1) {
        let text = text_book(model, &next.path);
        push(
            &mut model.read,
            next.path,
            next.asset_id,
            next.name,
            next.thumbnail,
            text,
        );
    }
}

/// 滚到了下一本：前面的都读完了，页面换到那个素材。正在改字段或开着菜单时先不换。
pub(super) fn follow(model: &mut ShellViewModel, at: usize, page: usize) {
    if page_track::held(model) {
        return;
    }
    let Some(book) = model.read.books.get(at) else {
        return;
    };
    let (path, asset_id) = (book.path.clone(), book.asset_id.clone());
    for passed in model.read.at..at {
        record(model, passed, true);
    }
    model.read.following = Some(path);
    model.read.page = page;
    model.read.ended = false;
    group_list::open(model, &asset_id);
    let state = &mut model.read;
    if state.following.as_deref() != model.inspect.open_path() {
        // 没打开成（组里已经没有它了）：不再接着它，免得每次滚动都再试。
        state.following = None;
        state.books.truncate(state.at + 1);
        state.page = state.sizes().len().saturating_sub(1);
    }
}

/// 点了画面：左半边和右半边。
pub(in crate::shell) fn clicked(model: &ShellViewModel, left: bool) -> Option<ShellMessage> {
    let forward = left == model.read.way.leftward();
    let paged = model.read.way.layout != Layout::Strip;
    (paged && super::turning(model))
        .then(|| read_message(ReadMessage::Step(if forward { 1 } else { -1 })))
}

/// 左右方向键：照翻的方向；连着往下读时右边是后一页。
pub(in crate::shell) fn arrow(
    model: &ShellViewModel,
    step: i32,
    key: &KeyInput,
) -> Option<ShellMessage> {
    // 按住不放时，等下一本的详情回来再翻。
    if !super::turning(model) || key.repeat && model.detail_asks.pending() {
        return None;
    }
    let step = if model.read.way.leftward() {
        -step
    } else {
        step
    };
    Some(read_message(ReadMessage::Step(step)))
}

/// 全屏时滚轮翻页，往下是后一开。连着往下读时滚轮归滚动区。
pub(in crate::shell) fn wheel(
    model: &mut ShellViewModel,
    delta: f32,
    pixels: bool,
) -> Option<ShellMessage> {
    if !super::turning(model) || model.read.way.layout == Layout::Strip || !delta.is_finite() {
        return None;
    }
    let turned = if pixels { delta } else { delta.signum() * TURN };
    let state = &mut model.read;
    // 换了方向从头攒。
    if state.turned * turned < 0.0 {
        state.turned = 0.0;
    }
    state.turned += turned;
    if state.turned.abs() < TURN {
        return None;
    }
    let step = if state.turned < 0.0 { 1 } else { -1 };
    state.turned = 0.0;
    Some(read_message(ReadMessage::Step(step)))
}
