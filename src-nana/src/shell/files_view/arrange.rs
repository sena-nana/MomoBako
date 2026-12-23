//! 「段落」和「版面」两种布局的排版：输入每张卡片的比例和形状，输出每行或每块的位置。
//!
//! 只做计算，不建控件。段落按行交给虚拟列表，版面按「块」交给虚拟列表：一块是一片填满的格子，
//! 块与块之间没有跨越的卡片，所以滚动时可以整块建、整块销毁。

/// 段落里一行的一张卡片。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct RowItem {
    pub index: usize,
    pub width: f32,
}

/// 段落的一行：各张等高。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Row {
    pub height: f32,
    pub items: Vec<RowItem>,
}

/// 极端比例的图不能独占一整行，也不能窄到看不清。
const MIN_ASPECT: f32 = 0.5;
const MAX_ASPECT: f32 = 2.6;

/// 把一段卡片排成两端对齐的行。`aspects` 是宽除以高，`target` 是想要的行高。
///
/// 算法：按目标行高依次放，放满一行后整行等比缩小到正好撑满宽度，所以行高不超过 `target`。
/// 末行放不满时不拉伸，保持目标行高靠左排。每行至少一张。
pub(super) fn justified_rows(aspects: &[f32], width: f32, target: f32, gap: f32) -> Vec<Row> {
    let width = width.max(1.0);
    let mut rows = Vec::new();
    let mut start = 0;
    let mut sum = 0.0;
    let ratio = |index: usize| {
        let aspect = aspects[index];
        if aspect.is_finite() && aspect > 0.0 {
            aspect.clamp(MIN_ASPECT, MAX_ASPECT)
        } else {
            1.0
        }
    };
    let close = |range: std::ops::Range<usize>, sum: f32, full: bool| {
        let gaps = gap * (range.len() - 1) as f32;
        let fitted = ((width - gaps) / sum).max(1.0);
        let height = if full { fitted } else { fitted.min(target) };
        Row {
            height,
            items: range
                .map(|index| RowItem {
                    index,
                    width: ratio(index) * height,
                })
                .collect(),
        }
    };
    for index in 0..aspects.len() {
        sum += ratio(index);
        let gaps = gap * (index - start) as f32;
        if sum * target + gaps >= width {
            rows.push(close(start..index + 1, sum, true));
            start = index + 1;
            sum = 0.0;
        }
    }
    if start < aspects.len() {
        rows.push(close(start..aspects.len(), sum, false));
    }
    rows
}

/// 版面里一张卡片想占几列几行，从最想要的到能接受的。
pub(super) type Spans = &'static [(usize, usize)];

/// 版面里一张卡片的位置，以格为单位。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Placed {
    pub index: usize,
    pub column: usize,
    pub row: usize,
    pub columns: usize,
    pub rows: usize,
}

/// 版面的一块：`rows` 行高，里面的卡片互不重叠。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Block {
    pub rows: usize,
    pub items: Vec<Placed>,
}

/// 按顺序把卡片装进一块块格子，一块最多 `block_rows` 行。
///
/// 算法：卡片依次找这一块里最靠上、再靠左的空位，先试最想要的形状，放不下再试后面的；
/// 都放不下就封块，从新的一块继续，所以顺序不会跳到更后面的块。封块时让卡片向右、向下长进
/// 相邻的空格，补掉零碎的洞；最后一块按用到的行数收短，不为了填满而拉大。
pub(super) fn pack_blocks(spans: &[Spans], columns: usize, block_rows: usize) -> Vec<Block> {
    let columns = columns.max(1);
    let block_rows = block_rows.max(1);
    let mut blocks = Vec::new();
    let mut grid = Grid::new(columns, block_rows);
    for (index, options) in spans.iter().enumerate() {
        if grid.place(index, options) {
            continue;
        }
        blocks.push(std::mem::replace(&mut grid, Grid::new(columns, block_rows)).finish(true));
        if !grid.place(index, options) {
            // 列数比所有候选都窄：占满一行。
            grid.occupy(Placed {
                index,
                column: 0,
                row: 0,
                columns,
                rows: options.last().map_or(1, |span| span.1.clamp(1, block_rows)),
            });
        }
    }
    if !grid.items.is_empty() {
        blocks.push(grid.finish(false));
    }
    blocks
}

struct Grid {
    columns: usize,
    rows: usize,
    used: Vec<bool>,
    items: Vec<Placed>,
}

impl Grid {
    fn new(columns: usize, rows: usize) -> Self {
        Self {
            columns,
            rows,
            used: vec![false; columns * rows],
            items: Vec::new(),
        }
    }

    fn free(&self, column: usize, row: usize, columns: usize, rows: usize) -> bool {
        column + columns <= self.columns
            && row + rows <= self.rows
            && (row..row + rows)
                .all(|y| (column..column + columns).all(|x| !self.used[y * self.columns + x]))
    }

    fn fill(&mut self, column: usize, row: usize, columns: usize, rows: usize) {
        for y in row..row + rows {
            for x in column..column + columns {
                self.used[y * self.columns + x] = true;
            }
        }
    }

    fn occupy(&mut self, item: Placed) {
        self.fill(item.column, item.row, item.columns, item.rows);
        self.items.push(item);
    }

    fn place(&mut self, index: usize, options: Spans) -> bool {
        for &(columns, rows) in options {
            for row in 0..self.rows {
                for column in 0..self.columns {
                    if self.free(column, row, columns, rows) {
                        self.occupy(Placed {
                            index,
                            column,
                            row,
                            columns,
                            rows,
                        });
                        return true;
                    }
                }
            }
        }
        false
    }

    fn finish(mut self, grow: bool) -> Block {
        if grow {
            for index in 0..self.items.len() {
                let mut item = self.items[index];
                while self.free(item.column + item.columns, item.row, 1, item.rows) {
                    self.fill(item.column + item.columns, item.row, 1, item.rows);
                    item.columns += 1;
                }
                while self.free(item.column, item.row + item.rows, item.columns, 1) {
                    self.fill(item.column, item.row + item.rows, item.columns, 1);
                    item.rows += 1;
                }
                self.items[index] = item;
            }
        }
        let rows = self
            .items
            .iter()
            .map(|item| item.row + item.rows)
            .max()
            .unwrap_or(0);
        Block {
            rows,
            items: self.items,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_rows_reach_the_edge_and_never_exceed_the_target_height() {
        let aspects = [1.5, 0.7, 1.0, 1.8, 0.6, 1.2, 1.0, 9.0, 0.1, f32::NAN, 1.0];
        let rows = justified_rows(&aspects, 600.0, 160.0, 14.0);
        let order = rows
            .iter()
            .flat_map(|row| row.items.iter().map(|item| item.index))
            .collect::<Vec<_>>();
        assert_eq!(order, (0..aspects.len()).collect::<Vec<_>>());
        let (last, full) = rows.split_last().unwrap();
        for row in full {
            let width = row.items.iter().map(|item| item.width).sum::<f32>()
                + 14.0 * (row.items.len() - 1) as f32;
            assert!((width - 600.0).abs() < 0.1, "{width}");
            assert!(row.height <= 160.01 && row.height > 60.0, "{}", row.height);
        }
        assert!(last.height <= 160.0);
        assert!(justified_rows(&[], 600.0, 160.0, 14.0).is_empty());
        // 窄到放不下一张时也要有结果。
        assert!(justified_rows(&[2.0], 10.0, 160.0, 14.0)[0].items[0].width <= 10.01);
    }

    const WIDE: Spans = &[(3, 3), (2, 2)];
    const TALL: Spans = &[(2, 3), (1, 2)];
    const STRIP: Spans = &[(3, 1), (2, 1)];
    const SMALL: Spans = &[(1, 1)];

    fn check(spans: &[Spans], columns: usize) -> Vec<Block> {
        let blocks = pack_blocks(spans, columns, 6);
        let mut seen = Vec::new();
        for block in &blocks {
            let mut used = vec![0; columns * block.rows];
            for item in &block.items {
                seen.push(item.index);
                assert!(item.column + item.columns <= columns);
                for y in item.row..item.row + item.rows {
                    for x in item.column..item.column + item.columns {
                        used[y * columns + x] += 1;
                    }
                }
            }
            assert!(used.iter().all(|count| *count <= 1), "卡片重叠");
        }
        seen.sort_unstable();
        assert_eq!(
            seen,
            (0..spans.len()).collect::<Vec<_>>(),
            "每张卡片恰好一次"
        );
        blocks
    }

    #[test]
    fn blocks_hold_every_card_once_without_overlap() {
        let pool = [WIDE, TALL, STRIP, SMALL, SMALL, TALL, WIDE, STRIP];
        for columns in [1, 2, 4, 8, 12] {
            for count in [0, 1, 7, 50, 300] {
                let spans = (0..count)
                    .map(|index| pool[(index * 5 + index / 3) % pool.len()])
                    .collect::<Vec<_>>();
                check(&spans, columns);
            }
        }
    }

    #[test]
    fn earlier_cards_stay_in_earlier_blocks_and_holes_are_rare() {
        let pool = [WIDE, TALL, STRIP, SMALL, SMALL, TALL, WIDE, STRIP];
        let spans = (0..200)
            .map(|index| pool[index % pool.len()])
            .collect::<Vec<_>>();
        let blocks = check(&spans, 8);
        let mut last = None;
        for block in &blocks {
            let first = block.items.iter().map(|item| item.index).min();
            assert!(first > last, "块之间保持顺序");
            last = block.items.iter().map(|item| item.index).max();
        }
        let (filled, cells) = blocks[..blocks.len() - 1]
            .iter()
            .fold((0, 0), |sum, block| {
                let filled = block.items.iter().map(|item| item.columns * item.rows);
                (sum.0 + filled.sum::<usize>(), sum.1 + block.rows * 8)
            });
        assert!(filled * 100 >= cells * 95, "{filled}/{cells}");
    }
}
