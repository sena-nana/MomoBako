//! 动图的测试：缓存和解码线程、播放头、看图页的操作，以及列表里指针移上去才放。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;

use super::preview::fill_viewer;
use super::session::{Gate, run};
use super::*;
use crate::backend::services::image_codec::{AnimationFrame, FrameReader, FrameStep};
use crate::shell::ShellPage;
use crate::shell::image_view::tests::{loaded, scene, sized};
use crate::shell::image_view::{self, StageLook};
use crate::shell::view_harness::ShellHarness;

/// 每帧 100 字节的假动画，记下解过哪些帧。
struct Fake {
    info: AnimationInfo,
    /// 下一个要解的帧。
    at: usize,
    broken_at: Option<usize>,
    reads: Arc<Mutex<Vec<usize>>>,
    /// 正在解的有几个，最多时有几个。
    busy: Arc<(AtomicUsize, AtomicUsize)>,
}

impl Fake {
    fn new(frames: usize) -> Self {
        Self {
            info: info(frames, None),
            at: 0,
            broken_at: None,
            reads: Arc::default(),
            busy: Arc::default(),
        }
    }
}

impl FrameReader for Fake {
    fn info(&self) -> &AnimationInfo {
        &self.info
    }

    fn step(&mut self, index: usize) -> Result<FrameStep, String> {
        let running = self.busy.0.fetch_add(1, Ordering::SeqCst) + 1;
        self.busy.1.fetch_max(running, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(1));
        self.busy.0.fetch_sub(1, Ordering::SeqCst);
        let at = if self.at > index { 0 } else { self.at };
        if self.broken_at.is_some_and(|broken| at >= broken) {
            self.at = 0;
            return Err("坏了".into());
        }
        self.reads.lock().unwrap().push(at);
        self.at = at + 1;
        if at < index {
            return Ok(FrameStep::Passed(self.at));
        }
        let frame = frame(10);
        Ok(FrameStep::Ready(AnimationFrame {
            index,
            delay_ms: frame.delay_ms,
            image: image::RgbaImage::from_raw(5, 5, frame.rgba).expect("5×5"),
        }))
    }
}

fn info(frames: usize, plays: Option<u32>) -> AnimationInfo {
    AnimationInfo {
        frames,
        width: 5,
        height: 5,
        delays: vec![10; frames],
        plays,
    }
}

fn frame(delay_ms: u32) -> Frame {
    Frame {
        delay_ms,
        width: 5,
        height: 5,
        rgba: vec![255; 100],
    }
}

/// 在自己的线程里解 `reader`，返回会话、叫醒过几次和线程。
fn worker(
    mut reader: Fake,
    budget: usize,
    gate: &'static Gate,
) -> (Session, Arc<AtomicUsize>, std::thread::JoinHandle<()>) {
    let session = Session::new(1, budget);
    let shared = session.shared();
    let ready = Arc::new(AtomicUsize::new(0));
    let woken = ready.clone();
    let thread = std::thread::spawn(move || {
        run(&shared, &mut reader, gate, "测试.gif", || {
            woken.fetch_add(1, Ordering::SeqCst);
        });
    });
    (session, ready, thread)
}

fn until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "等不到：{what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

static WIDE: Gate = Gate::new(8);

/// 放不下整段时只留播放头前后的一段；往回看时把前面的一起解回来。
#[test]
fn a_long_animation_keeps_only_frames_near_the_playhead() {
    let (session, _, thread) = worker(Fake::new(10), 400, &WIDE);
    until("从头三帧", || session.cached() == [0, 1, 2]);
    assert!(session.take(5).is_none(), "还没解到");
    until("第六帧前后", || session.cached() == [4, 5, 6, 7]);
    assert!(session.take(5).is_some());
    session.take(3);
    until("往回", || session.cached() == [2, 3, 4, 5]);
    session.take(9);
    until("接到开头", || session.cached() == [0, 1, 8, 9]);
    drop(session);
    thread.join().expect("句柄放掉就收工");
}

/// 整段放得下时每帧只解一次；看不见时一帧都不解。
#[test]
fn a_short_animation_is_read_once_and_rests_when_hidden() {
    let reader = Fake::new(6);
    let reads = reader.reads.clone();
    let session = Session::new(1, usize::MAX);
    session.rest(true);
    let shared = session.shared();
    let thread = std::thread::spawn(move || {
        let mut reader = reader;
        run(&shared, &mut reader, &WIDE, "测试.gif", || {});
    });
    until("打开", || session.total() == Some(6));
    std::thread::sleep(Duration::from_millis(20));
    assert!(reads.lock().unwrap().is_empty(), "藏着不解");
    session.rest(false);
    until("全解出来", || session.cached().len() == 6);
    for index in [5, 0, 3] {
        assert!(session.take(index).is_some());
    }
    std::thread::sleep(Duration::from_millis(10));
    assert_eq!(*reads.lock().unwrap(), [0, 1, 2, 3, 4, 5]);
    drop(session);
    thread.join().unwrap();
}

/// 坏文件放到坏的那一帧为止，等着它的界面也会被叫醒。
#[test]
fn a_damaged_animation_ends_where_it_breaks() {
    let mut reader = Fake::new(8);
    reader.broken_at = Some(3);
    let (session, ready, thread) = worker(reader, usize::MAX, &WIDE);
    session.take(6);
    until("截短", || session.total() == Some(3));
    assert!(ready.load(Ordering::SeqCst) >= 1);
    assert_eq!(session.cached(), [0, 1, 2]);
    drop(session);
    thread.join().unwrap();

    let mut reader = Fake::new(8);
    reader.broken_at = Some(0);
    let (session, _, thread) = worker(reader, usize::MAX, &WIDE);
    thread.join().expect("一帧都没有就收工");
    assert_eq!(session.total(), Some(0));
}

/// 同时在解的不超过闸门放行的数。
#[test]
fn only_so_many_frames_are_read_at_once() {
    static NARROW: Gate = Gate::new(2);
    let busy: Arc<(AtomicUsize, AtomicUsize)> = Arc::default();
    let workers: Vec<_> = (0..5)
        .map(|_| {
            let mut reader = Fake::new(12);
            reader.busy = busy.clone();
            worker(reader, usize::MAX, &NARROW)
        })
        .collect();
    for (session, _, _) in &workers {
        until("全解出来", || session.cached().len() == 12);
    }
    assert!(busy.1.load(Ordering::SeqCst) <= 2);
}

/// 往后跳很多帧时一步只走一帧：途中改了主意就去新的地方，关掉就停，别的动图也轮得到。
#[test]
fn a_long_jump_can_be_interrupted() {
    static ONE: Gate = Gate::new(1);
    let reader = Fake::new(1_000_000);
    let reads = reader.reads.clone();
    let (session, _, thread) = worker(reader, 400, &ONE);
    session.take(900_000);
    until("走起来", || reads.lock().unwrap().len() > 20);
    let (other, _, second) = worker(Fake::new(6), usize::MAX, &ONE);
    until("别的也在解", || other.cached().len() == 6);
    second.join().expect("整段解好就收工");
    session.take(2);
    until("回到前面", || session.take(2).is_some());
    session.take(900_000);
    drop(session);
    thread.join().expect("途中也停得下");
    assert!(reads.lock().unwrap().len() < 100_000);
}

/// 整段解好以后线程收工、文件关上，画面照放；没解完的调 `close` 也会等到关上。
#[test]
fn the_file_is_closed_when_nothing_more_is_read() {
    let open = |frames: usize, budget: usize| {
        let session = Session::new(1, budget);
        let (shared, working) = (session.shared(), session.shared().work());
        let thread = std::thread::spawn(move || {
            let _working = working;
            run(&shared, &mut Fake::new(frames), &WIDE, "测试.gif", || {});
        });
        (session, thread)
    };
    let (session, thread) = open(4, usize::MAX);
    until("关上文件", || !session.holds_file());
    thread.join().unwrap();
    assert!((0..4).all(|index| session.take(index).is_some()));

    let (session, thread) = open(1_000, 400);
    until("解了几帧", || session.cached().len() == 3);
    assert!(session.holds_file());
    assert!(session.close(Duration::from_secs(10)));
    thread.join().unwrap();

    // 线程卡住时只等这么久。
    let session = Session::new(1, 400);
    let _working = session.shared().work();
    assert!(!session.close(Duration::from_millis(5)));
}

fn player(delays: &[u32], plays: Option<u32>) -> Player {
    let session = Session::new(1, usize::MAX);
    session
        .shared()
        .fill(delays.iter().map(|delay| frame(*delay)).collect());
    Player::new(session, info(delays.len(), plays))
}

/// 每帧按自己的时长走，一次过去很久时该换几帧换几帧；睡醒不补。
#[test]
fn frames_last_as_long_as_the_file_says() {
    let mut player = player(&[30, 100, 20], None);
    assert_eq!((player.index(), player.due_in()), (0, Some(30)));
    player.pass(29);
    assert!(!player.advance());
    player.pass(1);
    assert!(player.advance());
    assert_eq!((player.index(), player.due_in()), (1, Some(100)));
    player.pass(125);
    assert!(player.advance());
    assert_eq!((player.index(), player.due_in()), (0, Some(25)));
    player.pass(3_600_000);
    player.advance();
    assert!(player.playing(), "一直循环");
}

/// 放够文件写的遍数停在最后一帧，再按播放从头来。
#[test]
fn playing_stops_after_the_last_pass() {
    let mut player = player(&[10, 10], Some(2));
    player.pass(1_000);
    player.advance();
    assert_eq!((player.index(), player.playing()), (1, false));
    assert!(!player.stopped(), "自己放完的不算停住");
    player.hold(true);
    player.seek(0);
    player.hold(false);
    assert!(player.stopped(), "又拖过就算");
    player.seek(1);
    player.toggle();
    player.pass(1_000);
    player.advance();
    assert_eq!(player.due_in(), None);
    player.toggle();
    assert_eq!((player.index(), player.playing()), (0, true));
    player.pass(30);
    player.advance();
    assert_eq!(player.index(), 1, "又能放两遍");
    assert!(player.playing());
}

/// 停住以后一帧一帧走，两头接起来；拖着时先停，松手接着放。
#[test]
fn stepping_and_scrubbing() {
    let mut player = player(&[10, 10, 10], None);
    player.toggle();
    player.step(-1);
    assert_eq!(player.index(), 2);
    player.step(1);
    assert_eq!((player.index(), player.due_in()), (0, None));
    player.toggle();
    player.hold(true);
    player.seek(9);
    assert_eq!((player.index(), player.due_in()), (2, None));
    player.hold(false);
    assert_eq!(player.due_in(), Some(10));
}

/// 下一帧没解好时画面留在前一帧，解好了从它换上时算起，不连跳。
#[test]
fn a_late_frame_is_waited_for() {
    let session = Session::new(1, usize::MAX);
    let mut player = Player::new(session.clone(), info(2, None));
    assert!(player.picture().is_none());
    assert_eq!(player.due_in(), None);
    player.pass(500);
    session.shared().fill(vec![frame(40), frame(40)]);
    assert!(player.advance());
    assert_eq!((player.index(), player.due_in()), (0, Some(40)));
}

/// 看图页打开一张动图，三帧，每帧 50 毫秒。
fn viewing(plays: Option<u32>) -> ShellViewModel {
    let mut model = scene();
    model.files.rows[1].path = "二.gif".into();
    model.files.rows[1].name = "二.gif".into();
    model.files.rows[1].extension = Some("gif".into());
    let open = crate::shell::files::FilesMessage::OpenRow("二.gif".into());
    model.reduce(ShellMessage::Files(open));
    loaded(&mut model, "二.gif", (600, 400));
    // 像素是直接放进去的，补一次归约收尾才轮到动图。
    sized(&mut model, false);
    let frames = (0..3).map(|_| (50, vec![255; 100])).collect();
    fill_viewer(&mut model, (5, 5), frames, plays);
    model
}

fn send(model: &mut ShellViewModel, message: MotionMessage) {
    model.reduce(motion_message(message));
}

/// 看图页打开就放，计时器只在换帧时要画；右边写着几帧、多久、放几遍。
#[test]
fn the_viewer_plays_when_it_opens() {
    let mut model = viewing(None);
    assert_eq!(
        words(&model).as_deref(),
        Some("动图，3 帧，每帧 50 毫秒，一直循环")
    );
    let look = model.motion.look().expect("在放");
    assert!(look.playing && look.index == 0 && look.total == 3);
    assert_eq!(model.motion.due_in(), Some(50));
    tick(&mut model, 20);
    assert!(!model.motion.take_redraw());
    tick(&mut model, 30);
    assert!(model.motion.take_redraw());
    assert_eq!(model.motion.look().unwrap().index, 1);
    assert_eq!(
        words(&viewing(Some(4))).as_deref(),
        Some("动图，3 帧，每帧 50 毫秒，放 4 遍")
    );
}

/// 控制两秒后隐去，停住时一直在；窗口看不见时不走也不解；换素材、离开就放掉。
#[test]
fn the_viewer_rests_and_lets_go() {
    let mut model = viewing(None);
    assert!(image_view::controls_visible(&model));
    image_view::tick(&mut model, 2_000);
    assert!(!image_view::controls_visible(&model));
    send(&mut model, MotionMessage::Toggle);
    assert!(image_view::controls_visible(&model));
    send(&mut model, MotionMessage::Toggle);

    let session = model.motion.viewer.as_ref().unwrap().session.clone();
    model.motion.set_hidden(true);
    assert!(session.resting());
    assert_eq!(model.motion.due_in(), None);
    tick(&mut model, 500);
    assert_eq!(model.motion.look().unwrap().index, 0);
    model.motion.set_hidden(false);
    assert!(!session.resting() && model.motion.due_in().is_some());

    let exit = crate::shell::files::FilesMessage::ExitPreview;
    model.reduce(ShellMessage::Files(exit));
    assert!(model.motion.viewer.is_none());
}

/// 正在看的图换了内容：重新读画面和详情；动图换成静态的就不再放，静态的换成动图又放起来。
#[test]
fn a_replaced_picture_is_shown_as_it_is_now() {
    use crate::shell::inspect::InspectEffect;
    let mut model = viewing(None);
    // 同步以后列表静默重读回来，这一行的修改时间和帧数都是新的。
    let replace = |model: &mut ShellViewModel, at: &str, frames: usize| {
        let mut rows: Vec<_> = model.files.rows.iter().cloned().collect();
        rows[1].modified_at = at.into();
        rows[1].metadata.insert("frameCount".into(), json!(frames));
        model.files.carry_thumbnails(&mut rows);
        model.files.rows = rows.into_iter().collect();
        model.inspect.take_effects();
        sized(model, false);
        let effects = model.inspect.take_effects();
        let reads =
            |wanted: fn(&InspectEffect) -> bool| effects.iter().filter(|e| wanted(e)).count();
        (
            reads(
                |effect| matches!(effect, InspectEffect::LoadImage { path, .. } if path == "二.gif"),
            ),
            reads(|effect| matches!(effect, InspectEffect::ReloadAsset { .. })),
        )
    };
    model.files.rows[1].modified_at = "1".into();
    assert_eq!(replace(&mut model, "1", 3), (0, 0), "没变的不重读");
    assert!(model.motion.look().is_some());

    assert_eq!(replace(&mut model, "2", 1), (1, 1));
    assert!(model.motion.viewer.is_none());
    model.motion.take_opens();
    loaded(&mut model, "二.gif", (600, 400));
    sized(&mut model, false);
    assert!(model.motion.take_opens().is_empty(), "现在是静态图");

    assert_eq!(replace(&mut model, "3", 3), (1, 1));
    loaded(&mut model, "二.gif", (600, 400));
    sized(&mut model, false);
    assert_eq!(model.motion.take_opens().len(), 1, "换成动图又放起来");
}

/// 静态的格式、记着只有一帧的都不试；打开以后发现不会动的照静态图显示。
#[test]
fn still_pictures_are_left_alone() {
    let mut model = scene();
    model
        .files
        .rows
        .iter_mut()
        .for_each(|row| _ = row.metadata.insert("frameCount".into(), json!(1)));
    let next = image_view::ImageViewMessage::Step(-1);
    model.reduce(image_view::image_message(next));
    loaded(&mut model, "一.png", (60, 40));
    model.motion.take_opens();
    sized(&mut model, false);
    assert!(model.motion.viewer.is_none() && model.motion.take_opens().is_empty());

    let mut model = scene();
    sized(&mut model, false);
    let open = model.motion.take_opens().pop().expect("PNG 可能会动");
    let id = open.shared.id;
    send(&mut model, MotionMessage::Opened { id, info: None });
    assert_eq!(model.motion.look(), None);
    sized(&mut model, false);
    assert!(model.motion.take_opens().is_empty(), "不再试第二次");
}

/// 画面上有播放钮、进度线和帧号；停住以后左右键一帧一帧看，放着时照样换素材。
#[test]
fn the_controls_drive_the_viewer() {
    let mut harness = ShellHarness::mount_at(viewing(None), 1440.0, 900.0);
    let text = |harness: &ShellHarness| {
        let id = harness.keyed("watch-clock").expect("帧号");
        let world = harness.document().context().world();
        world.text(id).unwrap_or_default().to_string()
    };
    assert_eq!(text(&harness), "第 1 / 3 帧");
    harness.click_label("停住");
    assert!(harness.model.motion.paused());
    harness.shortcut("ArrowRight", nana_ui::InputModifiers::default());
    assert_eq!(text(&harness), "第 2 / 3 帧");
    // 指针还停在播放钮上：悬停提示跟着换字，移开再和新挂的比。
    let still = nana_ui::InputModifiers::default();
    let tooltip = |harness: &ShellHarness| {
        let id = harness.keyed("motion-play").expect("播放钮");
        let button = nana_ui::runtime::Entity::<nana_ui::runtime::IconButton>::from_stable_id(id);
        let context = harness.document().context();
        let read = context.read(button, |button| button.tooltip.clone());
        read.expect("图标按钮").expect("有悬停提示").label
    };
    assert_eq!(&*tooltip(&harness), "播放");
    harness.pointer(nana_ui::PointerPhase::Move, 700.0, 5.0, still);
    harness.assert_same_as_fresh_mount();
    harness.click_label("播放");
    harness.shortcut("ArrowRight", nana_ui::InputModifiers::default());
    assert_eq!(harness.model.inspect.open_path(), Some("三.mp3"));
    assert!(harness.model.motion.look().is_none());
}

/// 只放一遍的自己放完以后，左右键照样换到下一张。
#[test]
fn arrows_move_on_after_the_last_pass() {
    let mut harness = ShellHarness::mount_at(viewing(Some(1)), 1440.0, 900.0);
    tick(&mut harness.model, 500);
    let look = harness.model.motion.look().expect("还开着");
    assert!(!look.playing && !harness.model.motion.paused());
    harness.shortcut("ArrowRight", nana_ui::InputModifiers::default());
    assert_eq!(harness.model.inspect.open_path(), Some("三.mp3"));
}

/// 改名、移动、删除以前先放开还占着的文件，有结果以后才再开；整段解好的不占文件，接着放。
#[test]
fn changing_the_file_lets_go_of_it_first() {
    use crate::backend::services::repository::{OperationAction, OperationRequest};
    use crate::shell::files::FilesEffect;
    let mut model = viewing(None);
    let repo_id = model.workspace.active_repo_id.clone().expect("有资源库");
    model.files.take_effects();
    let rename = |path: &str, name: &str| FilesEffect::Rename {
        repo_id: repo_id.clone(),
        path: path.into(),
        new_name: name.into(),
        expected: Vec::new(),
    };
    // 不占文件：照放，名字跟着换。
    send(&mut model, MotionMessage::Scrub(1));
    model.files.enqueue(rename("二.gif", "新.gif"));
    send(&mut model, MotionMessage::Release);
    assert_eq!(model.motion.look().expect("还在放").index, 1);
    model.files.take_effects();
    yield_files::settled(&mut model, &repo_id, true, None);
    model.files.rows[1].path = "新.gif".into();
    sized(&mut model, false);
    assert_eq!(model.motion.look().expect("还在放").index, 1);
    assert_eq!(model.motion.viewer.as_ref().unwrap().path, "新.gif");

    // 占着文件：线程关上文件以后变更才交出去，途中不再开。撤销和重做一样。
    let again = |action| FilesEffect::ApplyOperation {
        request: OperationRequest {
            repo_id: repo_id.clone(),
            action,
            operation_id: Some("op".into()),
        },
        moves_files: true,
    };
    let changes = [
        rename("新.gif", "二.gif"),
        again(OperationAction::Undo),
        again(OperationAction::Redo),
    ];
    for change in changes {
        let shared = model.motion.viewer.as_ref().unwrap().session.shared();
        let working = shared.work();
        let thread = std::thread::spawn(move || {
            until("界面放开", || shared.closed());
            drop(working);
        });
        model.motion.take_opens();
        model.files.enqueue(change);
        send(&mut model, MotionMessage::Release);
        assert!(model.motion.viewer.is_none());
        thread.join().unwrap();
        model.files.take_effects();
        sized(&mut model, false);
        assert!(model.motion.take_opens().is_empty(), "变更还没有结果");
        yield_files::settled(&mut model, &repo_id, false, None);
        sized(&mut model, false);
        assert_eq!(model.motion.take_opens().len(), 1, "没成也重新开");
    }
}

/// 全屏的控制和缩放同一行；窗口窄时先收起字，进度线再短。
#[test]
fn full_screen_controls_share_the_zoom_row() {
    let mut model = viewing(None);
    model.reduce(image_view::image_message(
        image_view::ImageViewMessage::EnterFull,
    ));
    let mut harness = ShellHarness::mount_at(model, 1440.0, 900.0);
    let row = |harness: &mut ShellHarness, width: f32| {
        let sized = image_view::ImageViewMessage::StageSized {
            full: true,
            width,
            height: 900.0,
        };
        harness.settle(vec![image_view::image_message(sized)]);
        let play = harness.center(harness.keyed("motion-play").expect("播放钮"));
        let shrink = harness.center(harness.keyed("image-shrink").expect("缩小"));
        assert!((play.1 - shrink.1).abs() < 1.0, "{play:?} {shrink:?}");
        assert!(play.0 < shrink.0);
        let words = harness.keyed("image-fit").is_some();
        assert_eq!(words, harness.keyed("image-fit-icon").is_none());
        words
    };
    assert!(row(&mut harness, 1440.0));
    assert!(!row(&mut harness, 700.0));
}

/// 够大时压在图片里，小图和窄图用小条；都不出舞台，也不压着百分比。
#[test]
fn controls_fit_the_picture() {
    let at = |x: f32, y: f32, width: f32, height: f32| {
        MotionPlace::of(&StageLook {
            area: Some(image_view::Area {
                x,
                y,
                width,
                height,
            }),
            stage: [800.0, 600.0],
            ..StageLook::default()
        })
    };
    assert_eq!(
        at(100.0, 50.0, 600.0, 400.0),
        Some(MotionPlace::Inside {
            left: 100.0,
            bottom: 150.0,
            width: 600.0,
            chip: false,
        })
    );
    assert_eq!(
        at(-200.0, -100.0, 1200.0, 900.0),
        Some(MotionPlace::Inside {
            left: 0.0,
            bottom: 0.0,
            width: 800.0,
            chip: true,
        })
    );
    let Some(MotionPlace::Pill {
        left,
        bottom,
        width,
    }) = at(370.0, 270.0, 60.0, 60.0)
    else {
        panic!("小图用小条");
    };
    assert_eq!(left + width / 2.0, 400.0);
    assert!(
        bottom > 200.0 && bottom < 270.0 - 32.0,
        "在图片下面：{bottom}"
    );
    let Some(MotionPlace::Pill { bottom, .. }) = at(350.0, 36.0, 100.0, 500.0) else {
        panic!("窄图用小条");
    };
    assert!(bottom > 64.0, "压在图片里：{bottom}");
    assert_eq!(MotionPlace::of(&StageLook::default()), None);
}

/// 列表里指针停够了才开，离开、打开预览就放掉；知道会动的写「动图」。
#[test]
fn a_card_plays_while_the_pointer_rests_on_it() {
    let mut model = ShellViewModel::for_page(ShellPage::FileList);
    let metadata = [("frameCount".to_string(), json!(3))].into();
    model.files.rows = vec![crate::shell::preview_fixture::row("动.gif", &metadata)].into();
    model.files.has_more = false;
    let formats = Formats::of(&model);
    assert!(formats.plays(&model.files.rows[0]) && known_moving(&model.files.rows[0]));
    let hover = |on| MotionMessage::Hover {
        path: "动.gif".into(),
        on,
    };
    send(&mut model, hover(true));
    assert_eq!(model.motion.due_in(), Some(HOVER_MS));
    tick(&mut model, HOVER_MS - 1);
    assert!(model.motion.take_opens().is_empty(), "划过去的不解");
    tick(&mut model, 1);
    assert_eq!(model.motion.card_path(), None, "第一帧还没解好，留着封面");
    let open = model.motion.take_opens().pop().expect("停够了");
    assert_eq!((open.path.as_str(), open.max_edge), ("动.gif", CARD_EDGE));
    open.shared.fill(vec![frame(10), frame(10), frame(10)]);
    let id = open.shared.id;
    let info = Some(info(3, None));
    send(&mut model, MotionMessage::Opened { id, info });
    assert_eq!(model.motion.card_path().as_deref(), Some("动.gif"));
    let first = model.motion.card_picture().unwrap().1;
    tick(&mut model, 10);
    assert_ne!(model.motion.card_picture().unwrap().1, first);
    send(&mut model, hover(false));
    assert!(model.motion.card.is_none() && model.motion.card_path().is_none());

    send(&mut model, hover(true));
    let open = crate::shell::files::FilesMessage::OpenRow("动.gif".into());
    model.reduce(ShellMessage::Files(open));
    loaded(&mut model, "动.gif", (60, 40));
    assert!(model.motion.card.is_none(), "打开预览就放掉");
}

/// 指针移上卡片就会动，封面上的「动图」让开；离开回到封面。
#[test]
fn the_card_layer_follows_the_pointer() {
    let mut model = ShellViewModel::for_page(ShellPage::FileList);
    let metadata = [("frameCount".to_string(), json!(3))].into();
    model.files.rows = vec![crate::shell::preview_fixture::row("动.gif", &metadata)].into();
    model.files.has_more = false;
    let mut harness = ShellHarness::mount_at(model, 1440.0, 900.0);
    let (x, y) = harness.center(harness.keyed("file-row-file:动.gif").expect("卡片"));
    let mut point = |x, y| {
        let still = nana_ui::InputModifiers::default();
        harness.pointer(nana_ui::PointerPhase::Move, x, y, still);
        let messages = harness.take_messages();
        harness.settle(messages);
        harness.model.motion.card.is_some()
    };
    assert!(point(x, y), "指针移上来");
    assert!(!point(2.0, 2.0), "指针离开");
}

/// 列表里没有会动的那一层，指针移上去不去解。
#[test]
fn a_list_row_does_not_open_the_file() {
    let mut model = ShellViewModel::for_page(ShellPage::FileList);
    let metadata = [("frameCount".to_string(), json!(3))].into();
    model.files.rows = vec![crate::shell::preview_fixture::row("动.gif", &metadata)].into();
    model.files.has_more = false;
    model.files.display_mode = crate::shell::files::DisplayMode::List;
    let mut harness = ShellHarness::mount_at(model, 1440.0, 900.0);
    let (x, y) = harness.center(harness.keyed("file-row-file:动.gif").expect("一行"));
    let still = nana_ui::InputModifiers::default();
    harness.pointer(nana_ui::PointerPhase::Move, x, y, still);
    let messages = harness.take_messages();
    harness.settle(messages);
    assert!(harness.model.motion.card.is_none());
}

/// 网格里正在放时切到列表就停；列表里移开也照说，不留着放。
#[test]
fn switching_to_the_list_stops_the_card() {
    use crate::shell::files::{DisplayMode, FilesMessage};
    let mut model = ShellViewModel::for_page(ShellPage::FileList);
    let metadata = [("frameCount".to_string(), json!(3))].into();
    model.files.rows = vec![crate::shell::preview_fixture::row("动.gif", &metadata)].into();
    model.files.has_more = false;
    let hover = MotionMessage::Hover {
        path: "动.gif".into(),
        on: true,
    };
    send(&mut model, hover.clone());
    tick(&mut model, HOVER_MS);
    let open = model.motion.take_opens().pop().expect("停够了");
    assert!(!open.shared.closed());
    let list = FilesMessage::SetDisplayMode(DisplayMode::List);
    model.reduce(ShellMessage::Files(list));
    assert!(model.motion.card.is_none() && open.shared.closed());

    // 不管怎么留下来的，指针从列表那一行移开就放掉。
    send(&mut model, hover);
    let mut harness = ShellHarness::mount_at(model, 1440.0, 900.0);
    let (x, y) = harness.center(harness.keyed("file-row-file:动.gif").expect("一行"));
    for (x, y, open) in [(x, y, true), (2.0, 2.0, false)] {
        let still = nana_ui::InputModifiers::default();
        harness.pointer(nana_ui::PointerPhase::Move, x, y, still);
        let messages = harness.take_messages();
        harness.settle(messages);
        assert_eq!(harness.model.motion.card.is_some(), open);
    }
}
