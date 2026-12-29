//! 拖一次东西时用的卡片清单：列表里能排的卡片、各在第几张、哪几张正拖着。
//!
//! 指针每动一下都要问「底下这张是第几张、是不是拖着的」。列表有十万件时不能每次重新折一遍，所以第一次问的时候
//! 算好，跟着这次拖动留着；列表换了一版、换了地方或换了折不折组才重算（缩略图陆续补上不算换）。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::super::Place;
use super::{Slot, cards, complete, container, holds};
use crate::shell::ShellViewModel;
use crate::shell::files::{FileContext, ListedVersion};

/// 一张卡片，只留说得出放在哪要用的。
#[derive(Debug)]
struct Card {
    /// 领头的那个文件的路径和标题。
    path: String,
    title: String,
    /// 正拖着。
    held: bool,
}

/// 照某一版列表算好的。
#[derive(Debug)]
struct Laid {
    place: Place,
    version: ListedVersion,
    folded: bool,
    cards: Vec<Card>,
    /// 每个文件在第几张卡片里。
    at: HashMap<String, usize>,
    any_held: bool,
}

/// 这次拖动算好的清单，还没停到列表上时没有。
#[derive(Clone, Debug, Default)]
pub(crate) struct DragCards(Option<Arc<Laid>>);

impl DragCards {
    /// 眼前这一版的清单，对不上就重算。眼前不能排时没有。
    fn laid(&mut self, model: &ShellViewModel, paths: &[String]) -> Option<&Laid> {
        let place = container(model)?;
        let version = model.files.listed_version(&FileContext::from_model(model));
        let folded = model.files.folds_groups();
        let current = self.0.as_ref().is_some_and(|laid| {
            laid.place == place && laid.version == version && laid.folded == folded
        });
        if !current {
            let paths = paths.iter().map(String::as_str).collect::<HashSet<_>>();
            let mut at = HashMap::new();
            let folds = cards(model, &place).into_iter().enumerate();
            let cards = folds.map(|(index, card)| {
                let members = card.members.iter();
                at.extend(members.map(|row| (row.path.clone(), index)));
                Card {
                    path: card.lead.path.clone(),
                    title: card.lead.display_title(),
                    held: holds(&card, &paths),
                }
            });
            let cards = cards.collect::<Vec<_>>();
            self.0 = Some(Arc::new(Laid {
                any_held: cards.iter().any(|card| card.held),
                place,
                version,
                folded,
                cards,
                at,
            }));
        }
        self.0.as_deref()
    }

    /// 拖着 `paths` 停在 `target` 那张卡片上，会排到哪。`after` 是停在它的后半边：只有最后一张分前后，别的都是
    /// 排到它前面。停在自己上、停在不能排的上面时没有。`target` 空着是停在所有卡片的下面。
    pub(crate) fn slot(
        &mut self,
        model: &ShellViewModel,
        paths: &[String],
        target: Option<&str>,
        after: bool,
    ) -> Option<Slot> {
        let laid = self.laid(model, paths).filter(|laid| laid.any_held)?;
        let end = laid.cards.last()?;
        let last = || {
            complete(model).then(|| Slot::Last {
                after: end.path.clone(),
            })
        };
        let Some(target) = target else {
            return last().filter(|_| !end.held);
        };
        let index = *laid.at.get(target)?;
        let card = &laid.cards[index];
        if card.held {
            return None;
        }
        if after && index + 1 == laid.cards.len() {
            if let Some(slot) = last() {
                return Some(slot);
            }
        }
        Some(Slot::Before {
            path: card.path.clone(),
            title: card.title.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::acceptance_scene;
    use crate::shell::collections::{CollectionMessage, collection_message};
    use crate::shell::files::FileRow;
    use std::time::{Duration, Instant};

    /// 十万件里全选着拖：清单只算一次，指针动五百下不再扫列表；缩略图以外的内容换了才重算。
    #[test]
    fn a_large_list_is_laid_out_once_per_drag() {
        let mut model = acceptance_scene("live-files-plain");
        model.reduce(collection_message(CollectionMessage::CloseMenu));
        model.files.rows = (0..100_000)
            .map(|index| FileRow {
                path: format!("{index}.png"),
                name: format!("{index}.png"),
                kind: "file".into(),
                asset_id: Some(format!("id-{index}")),
                ..FileRow::default()
            })
            .collect();
        model.files.current_path = String::new();
        model.files.has_more = false;
        let paths = (1..100_000).map(|index| format!("{index}.png"));
        let paths = paths.collect::<Vec<_>>();
        let mut cards = DragCards::default();
        let onto = |cards: &mut DragCards, model: &ShellViewModel| {
            cards.slot(model, &paths, Some("0.png"), false)
        };
        let started = Instant::now();
        assert!(matches!(
            onto(&mut cards, &model),
            Some(Slot::Before { .. })
        ));
        let first = cards.0.clone().expect("算好了");
        let laid = started.elapsed();
        let started = Instant::now();
        for _ in 0..500 {
            assert!(onto(&mut cards, &model).is_some());
        }
        let moved = started.elapsed();
        assert!(Arc::ptr_eq(&first, cards.0.as_ref().expect("还在")));
        eprintln!("十万件：算一次 {laid:?}，再动五百下 {moved:?}");
        assert!(laid < Duration::from_secs(3), "{laid:?}");
        assert!(moved < Duration::from_millis(100), "{moved:?}");
        model.files.rows.pop();
        assert!(onto(&mut cards, &model).is_some());
        assert!(!Arc::ptr_eq(&first, cards.0.as_ref().expect("重算了")));
    }
}
