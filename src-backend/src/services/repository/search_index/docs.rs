//! 一组素材在索引里的编号，按位存；交、并、差都是整段算。

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct DocSet(Vec<u64>);

impl DocSet {
    pub(super) fn insert(&mut self, doc: i64) {
        let Ok(doc) = usize::try_from(doc) else {
            return;
        };
        let word = doc / 64;
        if word >= self.0.len() {
            self.0.resize(word + 1, 0);
        }
        self.0[word] |= 1 << (doc % 64);
    }

    pub(super) fn contains(&self, doc: i64) -> bool {
        usize::try_from(doc).is_ok_and(|doc| {
            self.0
                .get(doc / 64)
                .is_some_and(|word| word & (1 << (doc % 64)) != 0)
        })
    }

    pub(super) fn len(&self) -> usize {
        self.0.iter().map(|word| word.count_ones() as usize).sum()
    }

    pub(super) fn intersect(mut self, other: &Self) -> Self {
        self.0.truncate(other.0.len());
        for (word, other) in self.0.iter_mut().zip(&other.0) {
            *word &= other;
        }
        self
    }

    pub(super) fn union(mut self, other: &Self) -> Self {
        if self.0.len() < other.0.len() {
            self.0.resize(other.0.len(), 0);
        }
        for (word, other) in self.0.iter_mut().zip(&other.0) {
            *word |= other;
        }
        self
    }

    pub(super) fn without(mut self, other: &Self) -> Self {
        for (word, other) in self.0.iter_mut().zip(&other.0) {
            *word &= !other;
        }
        self
    }
}

/// 可能命中的范围：全部，或者这些。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Reach {
    All,
    Docs(DocSet),
}

impl Reach {
    pub(super) fn nothing() -> Self {
        Self::Docs(DocSet::default())
    }

    pub(super) fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::All, reach) | (reach, Self::All) => reach,
            (Self::Docs(left), Self::Docs(right)) => Self::Docs(left.intersect(&right)),
        }
    }

    pub(super) fn or(self, other: Self) -> Self {
        match (self, other) {
            (Self::Docs(left), Self::Docs(right)) => Self::Docs(left.union(&right)),
            _ => Self::All,
        }
    }
}
