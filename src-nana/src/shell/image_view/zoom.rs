//! 看图的缩放和平移：图片在舞台里画多大、画在哪，小地图标哪一块。只有算术，不碰界面。
//!
//! 位置记成「舞台中心对着图片的哪一点」（按图片宽高的比例），窗口改大小时看着的地方不跑。
//! 比例 1 是原始大小：图片的一个像素占一个逻辑像素。

/// 最多放大到原始大小的八倍。
const MAX_SCALE: f32 = 8.0;
/// 按一下「放大」「缩小」变多少。
const STEP: f32 = 1.25;
/// 滚轮每滚一行变多少，和 NanaUI 的看图控件相同。
const WHEEL_STEP: f32 = 1.12;
/// 触摸板按像素报滚动时，多少像素算一行。
const PIXELS_PER_LINE: f32 = 40.0;
/// 滚一次最多算几行，免得惯性一下跳到头。
const MAX_LINES: f32 = 3.0;
/// 小地图最宽和最高。
const MAP_WIDTH: f32 = 160.0;
const MAP_HEIGHT: f32 = 130.0;
/// 离「适合窗口」不到这么多就算回到适合窗口。
const SNAP: f32 = 0.005;

/// 宽和高。
pub(crate) type Extent = [f32; 2];

/// 一块矩形，相对舞台（或小地图）左上角。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Area {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// 画多大。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Mode {
    /// 适合窗口：整张看得到，比舞台小的图不拉大。
    #[default]
    Fit,
    Scale(f32),
}

/// 一张图的缩放和位置。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Zoom {
    mode: Mode,
    /// 舞台中心对着的点，按图片宽高的比例。
    center: [f32; 2],
}

impl Default for Zoom {
    fn default() -> Self {
        Self {
            mode: Mode::Fit,
            center: [0.5, 0.5],
        }
    }
}

/// 一张图和它的舞台，尺寸都大于 0。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Frame {
    image: Extent,
    stage: Extent,
    inset: Inset,
}

/// 适合窗口时舞台四边各留多少。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Inset {
    /// 左右一样。
    pub x: f32,
    pub top: f32,
    pub bottom: f32,
}

impl Inset {
    /// 一个方向上，起点那边留多少，和两头一共留多少。
    fn on(&self, axis: usize) -> (f32, f32) {
        if axis == 0 {
            (self.x, self.x * 2.0)
        } else {
            (self.top, self.top + self.bottom)
        }
    }
}

impl Frame {
    /// 有一边不是正数时没有：图片还没解出来，或者舞台还没排版。
    pub(crate) fn new(image: Extent, stage: Extent, inset: Inset) -> Option<Self> {
        let sized = |extent: Extent| extent.iter().all(|side| side.is_finite() && *side > 0.0);
        (sized(image) && sized(stage)).then_some(Self {
            image,
            stage,
            inset,
        })
    }

    /// 适合窗口的比例，不超过原始大小。
    fn fit(&self) -> f32 {
        let ratio = |axis: usize| self.room(axis) / self.image[axis];
        ratio(0).min(ratio(1)).min(1.0)
    }

    /// 一个方向上，四边留完以后还剩多少给图片。
    fn room(&self, axis: usize) -> f32 {
        (self.stage[axis] - self.inset.on(axis).1).max(1.0)
    }

    /// 能放到多大。
    fn limit(&self) -> f32 {
        MAX_SCALE.max(self.fit())
    }

    /// 一个方向上图片的起点：放得进留出来的空就在里面居中；再大，边距跟着匀速缩小，占满舞台时正好是 0；
    /// 比舞台还大时两头都不留空。
    fn origin(&self, axis: usize, center: f32, scale: f32) -> f32 {
        let drawn = self.image[axis] * scale;
        let stage = self.stage[axis];
        let room = self.room(axis);
        let start = self.inset.on(axis).0;
        if drawn <= room {
            start + (room - drawn) / 2.0
        } else if drawn <= stage {
            start * (stage - drawn) / (stage - room)
        } else {
            (stage / 2.0 - center * drawn).clamp(stage - drawn, 0.0)
        }
    }
}

impl Zoom {
    pub(crate) fn scale(&self, frame: &Frame) -> f32 {
        match self.mode {
            Mode::Fit => frame.fit(),
            Mode::Scale(scale) => scale.clamp(frame.fit(), frame.limit()),
        }
    }

    /// 正按「适合窗口」画。
    pub(crate) fn fits(&self) -> bool {
        self.mode == Mode::Fit
    }

    /// 正按「原始大小」画。
    pub(crate) fn actual(&self) -> bool {
        self.mode == Mode::Scale(1.0)
    }

    pub(crate) fn can_enlarge(&self, frame: &Frame) -> bool {
        self.scale(frame) < frame.limit()
    }

    pub(crate) fn can_shrink(&self, frame: &Frame) -> bool {
        self.scale(frame) > frame.fit() * (1.0 + SNAP)
    }

    /// 图片画在舞台的哪一块。
    pub(crate) fn area(&self, frame: &Frame) -> Area {
        let scale = self.scale(frame);
        Area {
            x: frame.origin(0, self.center[0], scale),
            y: frame.origin(1, self.center[1], scale),
            width: frame.image[0] * scale,
            height: frame.image[1] * scale,
        }
    }

    /// 图片超出舞台，能拖。
    pub(crate) fn overflows(&self, frame: &Frame) -> bool {
        let area = self.area(frame);
        area.width > frame.stage[0] + 0.5 || area.height > frame.stage[1] + 0.5
    }

    /// 换到 `scale`，舞台上 `at` 这一点下面的画面不动。
    ///
    /// 算法：先记下这一点对着图片的哪个比例位置，再反推换了比例以后舞台中心该对着哪里。
    /// 两头留空的部分由 [`Frame::origin`] 收回来，收完的位置写回去，之后往回拖不会先空走一段。
    fn rescale(&mut self, frame: &Frame, scale: f32, at: [f32; 2]) {
        let before = self.area(frame);
        let scale = scale.clamp(frame.fit(), frame.limit());
        let start = [before.x, before.y];
        let drawn = [before.width, before.height];
        for axis in 0..2 {
            let under = ((at[axis] - start[axis]) / drawn[axis]).clamp(0.0, 1.0);
            let next = frame.image[axis] * scale;
            self.center[axis] = under + (frame.stage[axis] / 2.0 - at[axis]) / next;
        }
        self.mode = Mode::Scale(scale);
        self.settle(frame);
    }

    /// 把位置收进图片范围，写回舞台中心对着的点。
    fn settle(&mut self, frame: &Frame) {
        let area = self.area(frame);
        self.center = [
            (frame.stage[0] / 2.0 - area.x) / area.width,
            (frame.stage[1] / 2.0 - area.y) / area.height,
        ];
    }

    /// 按倍数缩放；缩到适合窗口就停在适合窗口。
    fn by(&mut self, frame: &Frame, factor: f32, at: [f32; 2]) {
        let scale = self.scale(frame) * factor;
        if factor < 1.0 && scale <= frame.fit() * (1.0 + SNAP) {
            *self = Self::default();
            return;
        }
        self.rescale(frame, scale, at);
    }

    /// 按一下「放大」或「缩小」，以舞台中心为准。
    pub(crate) fn step(&mut self, frame: &Frame, enlarge: bool) {
        let factor = if enlarge { STEP } else { 1.0 / STEP };
        self.by(frame, factor, middle(frame));
    }

    /// 滚轮：往上滚（`delta` 为正）放大，以指针为准。`pixels` 时按像素报的。
    pub(crate) fn wheel(&mut self, frame: &Frame, delta: f32, pixels: bool, at: [f32; 2]) {
        if !delta.is_finite() || delta == 0.0 {
            return;
        }
        let lines = if pixels {
            delta / PIXELS_PER_LINE
        } else {
            delta
        };
        let factor = WHEEL_STEP.powf(lines.clamp(-MAX_LINES, MAX_LINES));
        self.by(frame, factor, at);
    }

    /// 原始大小，舞台中心下面的画面不动。
    pub(crate) fn show_actual(&mut self, frame: &Frame, at: Option<[f32; 2]>) {
        self.rescale(frame, 1.0, at.unwrap_or(middle(frame)));
    }

    /// 双击：适合窗口时放到原始大小，别的时候回到适合窗口。
    pub(crate) fn toggle(&mut self, frame: &Frame, at: [f32; 2]) {
        if self.fits() {
            self.show_actual(frame, Some(at));
        } else {
            *self = Self::default();
        }
    }

    /// 放大到图片上的这一块（左、上、宽、高，按图片宽高的比例），正好放进留出来的空里。
    pub(crate) fn show(&mut self, frame: &Frame, [x, y, width, height]: [f32; 4]) {
        let ratio =
            |axis: usize, part: f32| frame.room(axis) / (frame.image[axis] * part.max(0.001));
        let scale = ratio(0, width).min(ratio(1, height));
        self.mode = Mode::Scale(scale.clamp(frame.fit(), frame.limit()));
        self.center = [x + width / 2.0, y + height / 2.0];
        self.settle(frame);
    }

    /// 拖动画面：图片跟着指针走。
    pub(crate) fn pan(&mut self, frame: &Frame, dx: f32, dy: f32) {
        if !self.overflows(frame) || !dx.is_finite() || !dy.is_finite() {
            return;
        }
        let area = self.area(frame);
        self.center[0] -= dx / area.width;
        self.center[1] -= dy / area.height;
        self.settle(frame);
    }

    /// 把图片上按比例的这一点放到舞台中心。
    pub(crate) fn center_on(&mut self, frame: &Frame, point: [f32; 2]) {
        self.center = point.map(|part| part.clamp(0.0, 1.0));
        self.settle(frame);
    }

    /// 小地图的宽高，和标当前位置的那一块。图片没超出舞台时没有小地图。
    pub(crate) fn map(&self, frame: &Frame) -> Option<(Extent, Area)> {
        if !self.overflows(frame) {
            return None;
        }
        let area = self.area(frame);
        let shrink = (MAP_WIDTH / frame.image[0]).min(MAP_HEIGHT / frame.image[1]);
        let map = [frame.image[0] * shrink, frame.image[1] * shrink];
        let seen = |start: f32, drawn: f32, stage: f32, side: f32| {
            let from = (-start / drawn).clamp(0.0, 1.0);
            let to = ((stage - start) / drawn).clamp(0.0, 1.0);
            (from * side, (to - from) * side)
        };
        let (x, width) = seen(area.x, area.width, frame.stage[0], map[0]);
        let (y, height) = seen(area.y, area.height, frame.stage[1], map[1]);
        Some((
            map,
            Area {
                x,
                y,
                width,
                height,
            },
        ))
    }
}

fn middle(frame: &Frame) -> [f32; 2] {
    [frame.stage[0] / 2.0, frame.stage[1] / 2.0]
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVEN: Inset = Inset {
        x: 16.0,
        top: 16.0,
        bottom: 16.0,
    };

    fn frame(image: Extent, stage: Extent) -> Frame {
        Frame::new(image, stage, EVEN).expect("尺寸")
    }

    /// 舞台上 `at` 对着图片的哪个比例位置。
    fn under(zoom: &Zoom, frame: &Frame, at: [f32; 2]) -> [f32; 2] {
        let area = zoom.area(frame);
        [
            (at[0] - area.x) / area.width,
            (at[1] - area.y) / area.height,
        ]
    }

    fn close(a: [f32; 2], b: [f32; 2]) -> bool {
        (a[0] - b[0]).abs() < 0.001 && (a[1] - b[1]).abs() < 0.001
    }

    /// 大图整张放进舞台并居中，小图保持原始大小。
    #[test]
    fn fit_shows_the_whole_image_and_never_enlarges() {
        let large = frame([1600.0, 2000.0], [788.0, 624.0]);
        let zoom = Zoom::default();
        assert!((zoom.scale(&large) - 0.296).abs() < 0.0001);
        let area = zoom.area(&large);
        assert!((area.x * 2.0 + area.width - 788.0).abs() < 0.01, "左右居中");
        assert_eq!(area.y, 16.0);
        assert!(!zoom.overflows(&large) && zoom.map(&large).is_none());

        let small = frame([64.0, 32.0], [788.0, 624.0]);
        assert_eq!(zoom.scale(&small), 1.0);
        assert_eq!(zoom.area(&small).width, 64.0);
    }

    /// 滚轮放大以后，指针下面还是原来那一点。
    #[test]
    fn wheel_keeps_the_point_under_the_pointer() {
        let frame = frame([1600.0, 2000.0], [788.0, 624.0]);
        let mut zoom = Zoom::default();
        zoom.show_actual(&frame, None);
        let at = [500.0, 200.0];
        let before = under(&zoom, &frame, at);
        zoom.wheel(&frame, 1.0, false, at);
        assert!((zoom.scale(&frame) - 1.12).abs() < 0.0001);
        assert!(close(before, under(&zoom, &frame, at)));
        zoom.wheel(&frame, 40.0, true, at);
        assert!(
            (zoom.scale(&frame) - 1.12 * 1.12).abs() < 0.0001,
            "一行 40 像素"
        );
    }

    /// 一路缩小停在适合窗口，一路放大停在上限。
    #[test]
    fn zoom_stops_at_both_ends() {
        let frame = frame([1600.0, 2000.0], [788.0, 624.0]);
        let mut zoom = Zoom::default();
        assert!(!zoom.can_shrink(&frame));
        for _ in 0..40 {
            zoom.step(&frame, true);
        }
        assert_eq!(zoom.scale(&frame), MAX_SCALE);
        assert!(!zoom.can_enlarge(&frame));
        for _ in 0..40 {
            zoom.step(&frame, false);
        }
        assert!(zoom.fits());
    }

    /// 双击在两种大小之间切换，放大时以点的地方为准。
    #[test]
    fn toggle_switches_between_fit_and_actual() {
        let frame = frame([1600.0, 2000.0], [788.0, 624.0]);
        let mut zoom = Zoom::default();
        let at = [420.0, 300.0];
        let before = under(&zoom, &frame, at);
        zoom.toggle(&frame, at);
        assert!(zoom.actual());
        assert!(close(before, under(&zoom, &frame, at)));
        zoom.toggle(&frame, at);
        assert!(zoom.fits());
    }

    /// 拖到头不露空，往回拖马上动。
    #[test]
    fn pan_stops_at_the_edge() {
        let frame = frame([1600.0, 2000.0], [800.0, 600.0]);
        let mut zoom = Zoom::default();
        zoom.show_actual(&frame, None);
        zoom.pan(&frame, 5000.0, 0.0);
        assert!(zoom.area(&frame).x.abs() < 0.01);
        zoom.pan(&frame, -30.0, 0.0);
        assert!((zoom.area(&frame).x + 30.0).abs() < 0.01);
    }

    /// 小地图标出看得到的那一块，点哪里看哪里。
    #[test]
    fn map_marks_the_visible_part() {
        let frame = frame([1600.0, 2000.0], [800.0, 600.0]);
        let mut zoom = Zoom::default();
        zoom.show_actual(&frame, None);
        let (map, seen) = zoom.map(&frame).expect("小地图");
        assert!((map[0] - 104.0).abs() < 0.01 && (map[1] - 130.0).abs() < 0.01);
        assert!((seen.width - 52.0).abs() < 0.01 && (seen.height - 39.0).abs() < 0.01);
        zoom.center_on(&frame, [0.0, 0.0]);
        let (_, seen) = zoom.map(&frame).expect("小地图");
        assert!(seen.x.abs() < 0.01 && seen.y.abs() < 0.01);
    }

    /// 窗口改大小时，看着的地方不跑。
    #[test]
    fn resizing_keeps_what_is_in_the_middle() {
        let wide = frame([1600.0, 2000.0], [800.0, 600.0]);
        let narrow = frame([1600.0, 2000.0], [500.0, 600.0]);
        let mut zoom = Zoom::default();
        zoom.show_actual(&wide, Some([700.0, 100.0]));
        assert!(close(
            under(&zoom, &wide, [400.0, 300.0]),
            under(&zoom, &narrow, [250.0, 300.0])
        ));
    }

    /// 下面留得多时图片靠上；慢慢放大，图片不跳，占满舞台时贴着边。
    #[test]
    fn uneven_insets_close_smoothly() {
        let inset = Inset {
            x: 0.0,
            top: 36.0,
            bottom: 64.0,
        };
        let frame = Frame::new([400.0, 1000.0], [800.0, 600.0], inset).expect("尺寸");
        assert_eq!(Zoom::default().area(&frame).y, 36.0);
        let mut last = 36.0;
        for percent in 50..=60 {
            let y = frame.origin(1, 0.5, percent as f32 / 100.0);
            assert!((last - y).abs() < 8.0 && y <= last, "{percent}：{last} {y}");
            last = y;
        }
        assert_eq!(last, 0.0);
    }

    #[test]
    fn unsized_frames_are_refused() {
        assert!(Frame::new([0.0, 10.0], [10.0, 10.0], EVEN).is_none());
        assert!(Frame::new([10.0, 10.0], [f32::NAN, 10.0], EVEN).is_none());
    }
}
