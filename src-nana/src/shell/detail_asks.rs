//! 素材详情的读取次序：连着换素材时各次读取分开跑，先要的可能后到，只认最后要的那一份。

/// 要过几次、答到第几次。
#[derive(Clone, Copy, Debug, Default)]
pub struct DetailAsks {
    asked: u64,
    answered: u64,
}

impl DetailAsks {
    /// 又要一份，返回它的次序号。
    pub(crate) fn ask(&mut self) -> u64 {
        self.asked += 1;
        self.asked
    }

    /// 第 `ask` 份到了；是最后要的那一份才能用。
    pub(crate) fn answer(&mut self, ask: u64) -> bool {
        let latest = ask == self.asked;
        if latest {
            self.answered = ask;
        }
        latest
    }

    /// 不看了：还在路上的那几份都不用，也不再等。
    pub(crate) fn void(&mut self) {
        self.asked += 1;
        self.answered = self.asked;
    }

    /// 最后要的那一份还没到。
    pub(crate) fn pending(&self) -> bool {
        self.answered != self.asked
    }
}
