//! 把图层自己拼成一张图：没存整张图的 PSD、XCF，和单画一个文件夹时用。
//!
//! 每个图层先缩到要画的大小再混合。文件夹另开一张画布拼好再放回去，「穿透」的直接画在下面的画布上；
//! 剪贴蒙版的一串先和它的底层拼好再放。调整图层和图层样式不算。

use crate::blend::Blend;
use crate::canvas::{Canvas, Deadline, Tile, View};
use crate::document::Rect;

/// 几张画布合起来最多占这么多，超了就画小一点。
const MOST_BYTES: usize = 512 * 1024 * 1024;
/// 文件夹最多套这么深，再深的当成坏文件。
pub const MAX_LEVEL: usize = 100;

/// 拼图要知道的图层情况。
#[derive(Clone, Copy, Debug)]
pub struct Node {
    pub level: usize,
    pub group: bool,
    pub blend: Blend,
    pub opacity: f32,
    pub visible: bool,
    /// 剪贴到下面那个图层上。
    pub clipped: bool,
    /// 按线性光混合，GIMP 2.10 起有几种模式是这样。
    pub linear: bool,
    /// 只画在下面已经有东西的地方，GIMP 里除了正常都是这样。
    pub inside: bool,
}

/// 图层的画面从哪里来。编号就是在清单里的次序。
pub trait Layers {
    /// 从上到下的清单，文件夹在它里面的东西前面。
    fn nodes(&self) -> &[Node];
    /// 画一个图层，已经套上它的蒙版；没有画面的是 `None`。
    fn tile(&self, index: usize, view: &View, deadline: Deadline) -> Result<Option<Tile>, String>;
    /// 文件夹自己的蒙版，铺满整个画布，一个像素一个字节。
    fn group_mask(
        &self,
        index: usize,
        view: &View,
        deadline: Deadline,
    ) -> Result<Option<Vec<u8>>, String>;
}

/// 照文件夹的层数定画多大，让几张画布一起放得下。
fn view_for(nodes: &[Node], place: Rect, edge: u32) -> View {
    let deepest = nodes.iter().map(|node| node.level).max().unwrap_or(0);
    // 每层最多两张（拼到一半的和剪贴蒙版的），再加正在画的图层和写文件的余量。
    let most = MOST_BYTES / 4 / (2 * deepest.min(MAX_LEVEL) + 3);
    let view = View::fit(place, edge);
    if view.pixels() <= most {
        return view;
    }
    let shrink = (most as f64 / view.pixels() as f64).sqrt();
    let edge = f64::from(view.width.max(view.height)) * shrink;
    let view = View::fit(place, edge as u32);
    eprintln!("design layers composed at {} x {}", view.width, view.height);
    view
}

/// 拼出整张。
pub fn whole(
    layers: &dyn Layers,
    place: Rect,
    edge: u32,
    deadline: Deadline,
) -> Result<Canvas, String> {
    let nodes = layers.nodes();
    let view = view_for(nodes, place, edge);
    let mut canvas = Canvas::new(view.width, view.height);
    let composer = Composer {
        layers,
        nodes,
        view,
        deadline,
    };
    composer.run(0, nodes.len(), 0, &mut canvas)?;
    Ok(canvas)
}

/// 单画一个图层或一个文件夹：放在原处，不透明度按 100%，下面的不画。
pub fn alone(
    layers: &dyn Layers,
    index: usize,
    place: Rect,
    edge: u32,
    deadline: Deadline,
) -> Result<Canvas, String> {
    let nodes = layers.nodes();
    let end = nodes.get(index).map(|_| end_of(nodes, index));
    let end = end.ok_or("没有这个图层")?;
    let view = if nodes[index].group {
        view_for(&nodes[index..end], place, edge)
    } else {
        View::fit(place, edge)
    };
    let composer = Composer {
        layers,
        nodes,
        view,
        deadline,
    };
    let mut canvas = Canvas::new(view.width, view.height);
    composer.fill(index, 0, &mut canvas)?;
    Ok(canvas)
}

/// 一个图层连同里面的东西到哪里为止。
fn end_of(nodes: &[Node], index: usize) -> usize {
    let level = nodes[index].level;
    let after = nodes[index + 1..].iter();
    index + 1 + after.take_while(|node| node.level > level).count()
}

struct Composer<'a> {
    layers: &'a dyn Layers,
    nodes: &'a [Node],
    view: View,
    deadline: Deadline,
}

impl Composer<'_> {
    /// 拼 `from..to` 里同一层的图层，从最下面往上。
    fn run(&self, from: usize, to: usize, depth: usize, canvas: &mut Canvas) -> Result<(), String> {
        if depth > MAX_LEVEL {
            return Err("文件夹套得太深".into());
        }
        let mut heads = Vec::new();
        let mut at = from;
        while at < to {
            heads.push(at);
            at = end_of(self.nodes, at);
        }
        let mut left = heads.as_slice();
        while let Some((&base, above)) = left.split_last() {
            // 紧挨在上面的剪贴图层和它是一串。
            let clipped = above.iter().rev();
            let clipped = clipped.take_while(|index| self.nodes[**index].clipped);
            let clipped = clipped.count();
            let (above, clipped) = above.split_at(above.len() - clipped);
            left = above;
            if !self.nodes[base].visible {
                continue;
            }
            self.deadline.check()?;
            if clipped.is_empty() {
                self.put(base, depth, canvas, false)?;
            } else {
                self.put_clipped(base, clipped, depth, canvas)?;
            }
        }
        Ok(())
    }

    /// 底层和剪贴在它上面的先拼好，再照底层的混合模式放。
    fn put_clipped(
        &self,
        base: usize,
        clipped: &[usize],
        depth: usize,
        canvas: &mut Canvas,
    ) -> Result<(), String> {
        let mut own = Canvas::new(self.view.width, self.view.height);
        self.fill(base, depth, &mut own)?;
        for index in clipped.iter().rev() {
            if self.nodes[*index].visible {
                self.put(*index, depth, &mut own, true)?;
            }
        }
        merge(canvas, &whole_tile(own), &self.nodes[base], false);
        Ok(())
    }

    /// 把一个图层画在空画布上，不管它自己的混合模式和不透明度。
    fn fill(&self, index: usize, depth: usize, canvas: &mut Canvas) -> Result<(), String> {
        if !self.nodes[index].group {
            if let Some(tile) = self.layers.tile(index, &self.view, self.deadline)? {
                canvas.place(tile);
            }
            return Ok(());
        }
        self.run(index + 1, end_of(self.nodes, index), depth + 1, canvas)?;
        let mask = self.layers.group_mask(index, &self.view, self.deadline)?;
        if let Some(mask) = mask {
            fade(&mut canvas.rgba, &mask);
        }
        Ok(())
    }

    /// 把一个图层混进画布。`inside` 是只画在已经有东西的地方。
    fn put(
        &self,
        index: usize,
        depth: usize,
        canvas: &mut Canvas,
        inside: bool,
    ) -> Result<(), String> {
        let node = &self.nodes[index];
        if !node.group {
            if let Some(tile) = self.layers.tile(index, &self.view, self.deadline)? {
                merge(canvas, &tile, node, inside);
            }
            return Ok(());
        }
        if node.blend != Blend::PassThrough || inside {
            let mut own = Canvas::new(self.view.width, self.view.height);
            self.fill(index, depth, &mut own)?;
            merge(canvas, &whole_tile(own), node, inside);
            return Ok(());
        }
        let mask = self.layers.group_mask(index, &self.view, self.deadline)?;
        let end = end_of(self.nodes, index);
        if mask.is_none() && node.opacity >= 1.0 {
            return self.run(index + 1, end, depth + 1, canvas);
        }
        // 穿透的文件夹有蒙版或不透明度时，按它们在画之前和画之后之间取中间。
        let before = canvas.rgba.clone();
        self.run(index + 1, end, depth + 1, canvas)?;
        let after = canvas.rgba.chunks_exact_mut(4);
        for (at, (after, before)) in after.zip(before.chunks_exact(4)).enumerate() {
            let cover = mask.as_ref().map_or(255, |mask| mask[at]);
            between(before, after, node.opacity * f32::from(cover) / 255.0);
        }
        Ok(())
    }
}

fn whole_tile(canvas: Canvas) -> Tile {
    Tile {
        x: 0,
        y: 0,
        width: canvas.width,
        height: canvas.height,
        rgba: canvas.rgba,
    }
}

/// 透明度乘上蒙版。
pub fn fade(rgba: &mut [u8], mask: &[u8]) {
    for (pixel, cover) in rgba.chunks_exact_mut(4).zip(mask) {
        pixel[3] = ((u32::from(pixel[3]) * u32::from(*cover) + 127) / 255) as u8;
    }
}

/// 两个颜色之间按 `part` 取一点，颜色按透明度加权。
fn between(before: &[u8], after: &mut [u8], part: f32) {
    let (a0, a1) = (
        f32::from(before[3]) * (1.0 - part),
        f32::from(after[3]) * part,
    );
    let alpha = a0 + a1;
    if alpha > 0.0 {
        for channel in 0..3 {
            let sum = f32::from(before[channel]) * a0 + f32::from(after[channel]) * a1;
            after[channel] = (sum / alpha + 0.5) as u8;
        }
    }
    after[3] = (alpha + 0.5) as u8;
}

/// sRGB 换成线性光。
fn to_light(value: f32) -> f32 {
    if value <= 0.040_45 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

pub fn from_light(value: f32) -> f32 {
    if value <= 0.003_130_8 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}

/// 把一小块照图层的混合模式和不透明度混进画布。
fn merge(canvas: &mut Canvas, tile: &Tile, node: &Node, inside: bool) {
    let inside = inside || node.inside;
    let wide = canvas.width as usize;
    let row = tile.width as usize * 4;
    for (line, source) in tile.rgba.chunks_exact(row.max(1)).enumerate() {
        let from = (tile.y as usize + line) * wide + tile.x as usize;
        let to = &mut canvas.rgba[from * 4..from * 4 + row];
        let pairs = to.chunks_exact_mut(4).zip(source.chunks_exact(4));
        for (at, (below, top)) in pairs.enumerate() {
            let mut alpha = f32::from(top[3]) / 255.0 * node.opacity;
            if node.blend == Blend::Dissolve {
                // 溶解是按不透明度随机留下整个的像素，这里用位置算出固定的点子。
                let noise = ((from + at) as u32).wrapping_mul(2_654_435_761) >> 16;
                alpha = f32::from(u8::from((noise as f32) < alpha * 65_536.0));
            }
            mix_pixel(below, top, node, alpha, inside);
        }
    }
}

/// 一个像素，照 PDF 规范里的合成公式。`inside` 时结果的透明度就是下面的透明度。
fn mix_pixel(below: &mut [u8], top: &[u8], node: &Node, alpha: f32, inside: bool) {
    if alpha <= 0.0 || (inside && below[3] == 0) {
        return;
    }
    if alpha >= 1.0 && node.blend == Blend::Normal && !inside {
        below.copy_from_slice(&[top[0], top[1], top[2], 255]);
        return;
    }
    let read = |value: u8| {
        let value = f32::from(value) / 255.0;
        if node.linear {
            to_light(value)
        } else {
            value
        }
    };
    let under = f32::from(below[3]) / 255.0;
    let bottom: [f32; 3] = std::array::from_fn(|at| read(below[at]));
    let above: [f32; 3] = std::array::from_fn(|at| read(top[at]));
    let mixed = if under > 0.0 {
        node.blend.mix(bottom, above)
    } else {
        above
    };
    let keep = under * (1.0 - alpha);
    let both = alpha * under;
    let own = if inside { 0.0 } else { alpha * (1.0 - under) };
    let result = keep + both + own;
    for at in 0..3 {
        let value = (keep * bottom[at] + own * above[at] + both * mixed[at]) / result;
        let value = if node.linear {
            from_light(value)
        } else {
            value
        };
        below[at] = (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    }
    below[3] = (result * 255.0 + 0.5) as u8;
}
