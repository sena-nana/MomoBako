//! 标题上改了还没存好的字，按「哪个资源库的哪个地方」记。
//!
//! 一份字从打下去到后端说存好了才丢：交出去以后还留着，没存上就标成 [`Stage::Failed`]，换页、换资源库都不丢，
//! 回到那里还在输入框里。没存上的不自己重试，免得一直报同一个错；再改、再离开输入框一次才又存。

use super::Place;

/// 改了还没存的字，没动过的是 `None`。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Words {
    pub name: Option<String>,
    pub note: Option<String>,
}

impl Words {
    /// 说的是哪几样。
    fn kinds(&self) -> &'static str {
        match (&self.name, &self.note) {
            (Some(_), Some(_)) => "名字和说明",
            (Some(_), None) => "名字",
            _ => "说明",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Typing,
    /// 交给后端了，还没回来。
    Saving,
    /// 没存上。
    Failed,
}

/// 一个地方的字。
#[derive(Clone, Debug)]
pub(super) struct Draft {
    pub(super) repo_id: String,
    pub(super) place: Place,
    /// 开始改的时候这个地方叫什么，没存上时好说是哪里。
    called: String,
    pub(super) words: Words,
    stage: Stage,
    /// 手上的清单可能已经照这些字写过、后端却没有：再存时不能和清单比出「没变」。
    pub(super) unsure: bool,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Drafts(Vec<Draft>);

impl Drafts {
    fn at(&self, repo_id: &str, place: &Place) -> Option<usize> {
        let same = |draft: &Draft| draft.repo_id == repo_id && draft.place == *place;
        self.0.iter().position(same)
    }

    pub(super) fn words(&self, repo_id: &str, place: &Place) -> Option<&Words> {
        self.at(repo_id, place).map(|index| &self.0[index].words)
    }

    /// 要在这个地方改字。
    pub(super) fn edit(&mut self, repo_id: &str, place: Place, called: String) -> &mut Words {
        let index = self.at(repo_id, &place).unwrap_or_else(|| {
            self.0.push(Draft {
                repo_id: repo_id.into(),
                place,
                called,
                words: Words::default(),
                stage: Stage::Typing,
                unsure: false,
            });
            self.0.len() - 1
        });
        let draft = &mut self.0[index];
        draft.stage = Stage::Typing;
        &mut draft.words
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// 有没存上的。
    pub(super) fn any_failed(&self) -> bool {
        self.0.iter().any(|draft| draft.stage == Stage::Failed)
    }

    /// 这个地方删了，字不要了。
    pub(super) fn forget(&mut self, place: &Place) {
        self.0.retain(|draft| draft.place != *place);
    }

    /// 该交出去的几份。`again` 时连没存上的也再试一次。
    pub(super) fn ready(&self, again: bool, wanted: impl Fn(&Draft) -> bool) -> Vec<Draft> {
        let drafts = self.0.iter().filter(|draft| match draft.stage {
            Stage::Typing => wanted(draft),
            Stage::Failed => again && wanted(draft),
            Stage::Saving => false,
        });
        drafts.cloned().collect()
    }

    /// 交出去了的是 `words`；没有要存的就不留。
    pub(super) fn sent(&mut self, draft: &Draft, words: Words) {
        let Some(index) = self.at(&draft.repo_id, &draft.place) else {
            return;
        };
        if words == Words::default() {
            self.0.remove(index);
        } else {
            self.0[index].words = words;
            self.0[index].stage = Stage::Saving;
        }
    }

    /// 存好了。交出去以后又打过字的留着。
    pub(super) fn saved(&mut self, repo_id: &str, place: &Place, words: &Words) {
        if let Some(index) = self.at(repo_id, place)
            && self.0[index].stage == Stage::Saving
            && self.0[index].words == *words
        {
            self.0.remove(index);
        }
    }

    /// 没存上：字留着，交回哪个地方的什么没存上。
    pub(super) fn failed(&mut self, repo_id: &str, place: &Place, words: &Words) -> Option<String> {
        let index = self.at(repo_id, place)?;
        let draft = &mut self.0[index];
        draft.unsure = true;
        if draft.stage == Stage::Saving && draft.words == *words {
            draft.stage = Stage::Failed;
        }
        Some(format!("「{}」的{}", draft.called, words.kinds()))
    }

    /// 要退出了：在路上的说不准写进去没有，当成还没交出去的再存一次。
    pub(super) fn recall(&mut self) {
        for draft in &mut self.0 {
            if draft.stage == Stage::Saving {
                draft.stage = Stage::Typing;
                draft.unsure = true;
            }
        }
    }
}
