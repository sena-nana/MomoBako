//! 标签换名字：素材、标签分组、智能文件夹条件和仓库动作步骤里各自怎么改写。都是纯函数，不碰数据库。
//!
//! 名字比的时候不分大小写。改写过一次的再来一次不会再变，同步来的内容每次都能放心过一遍。

use super::*;
use crate::services::repository::eagle_import::repository_objects::action_tags_key;

/// 旧名字（小写）各自换成什么；没有新名字的是删掉。
#[derive(Default, Clone, Debug, PartialEq)]
pub(in super::super) struct Renames(HashMap<String, Option<String>>);

impl Renames {
    pub(in super::super) fn new<'a>(
        from: impl IntoIterator<Item = &'a String>,
        into: Option<&str>,
    ) -> Self {
        let into = into.map(str::to_string);
        Self(
            from.into_iter()
                .map(|tag| (tag_key(tag), into.clone()))
                .collect(),
        )
    }

    /// 已经并过的旧名字，各自指向一个新名字。
    pub(in super::super) fn pointers(pointers: impl IntoIterator<Item = (String, String)>) -> Self {
        let pointers = pointers.into_iter();
        Self(pointers.map(|(old, new)| (old, Some(new))).collect())
    }

    pub(in super::super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// 这个旧名字现在叫什么；不是旧名字的是空的。
    pub(in super::super) fn points_at(&self, tag: &str) -> Option<String> {
        self.get(tag).cloned().flatten()
    }

    pub(super) fn get(&self, tag: &str) -> Option<&Option<String>> {
        self.0.get(&tag_key(tag))
    }

    /// 换好的一串标签：新名字站在旧名字的位置，已经有了就只留一个。没有要换的是空的。
    pub(in super::super) fn tags(&self, tags: &[String]) -> Option<Vec<String>> {
        let mut seen = HashSet::new();
        let next = tags
            .iter()
            .filter_map(|tag| {
                self.get(tag)
                    .map_or_else(|| Some(tag.clone()), Clone::clone)
            })
            .filter(|tag| seen.insert(tag_key(tag)))
            .collect::<Vec<_>>();
        (next != tags && tags.iter().any(|tag| self.get(tag).is_some())).then_some(next)
    }

    /// 元数据里的 `tagGroups`，或者动作步骤里写着标签的那一格。改过的写成一串平的标签。
    pub(in super::super) fn value(&self, value: &serde_json::Value) -> Option<serde_json::Value> {
        let tags = metadata_tags_from_tag_groups(Some(value));
        self.tags(&tags).map(|tags| serde_json::json!(tags))
    }

    /// 换掉元数据里的标签，返回改没改。
    pub(in super::super) fn metadata(
        &self,
        metadata: &mut BTreeMap<String, serde_json::Value>,
    ) -> bool {
        let next = metadata.get("tagGroups").and_then(|tags| self.value(tags));
        let changed = next.is_some();
        metadata.extend(next.map(|tags| ("tagGroups".to_string(), tags)));
        changed
    }

    /// 标签分组。新名字已经在哪个组里就留在那里，旧名字直接拿掉；不在时站到旧名字原来的位置。
    /// 几个旧名字分在不同的组里，跟着排在最前的那个走，不会变成好几个组里都有。返回改没改。
    pub(in super::super) fn groups(&self, groups: &mut [RepositoryTagGroup]) -> bool {
        let mut keeps: HashMap<String, String> = HashMap::new();
        for tag in groups.iter().flat_map(|group| &group.tags) {
            match self.get(tag) {
                Some(Some(new)) => {
                    keeps.entry(tag_key(new)).or_insert_with(|| tag_key(tag));
                }
                Some(None) => {}
                None => {
                    keeps.insert(tag_key(tag), tag_key(tag));
                }
            }
        }
        // 只差大小写的旧名字也是新名字自己，照样留在原位。
        for (old, new) in &self.0 {
            let same = new.as_ref().is_some_and(|new| tag_key(new) == *old);
            if same && groups.iter().any(|group| has_tag(&group.tags, old)) {
                keeps.insert(old.clone(), old.clone());
            }
        }
        let mut changed = false;
        for group in groups {
            let mut next = group.tags.clone();
            next.retain(|tag| match self.get(tag) {
                Some(Some(new)) => keeps.get(&tag_key(new)) == Some(&tag_key(tag)),
                Some(None) => false,
                None => true,
            });
            let next = self.tags(&next).unwrap_or(next);
            changed |= next != group.tags;
            group.tags = next;
        }
        changed
    }

    /// 条件树里的标签，返回改没改。删掉的标签不改：条件留着原名，列出来是空的，比忽然什么都列出来好。
    ///
    /// `is` 换成新名字。`contains` 比的是一段文字，旧名字也可能是别的标签里的一段，所以留着，再加上新名字。
    pub(in super::super) fn condition(&self, condition: &mut Condition) -> bool {
        match condition {
            Condition::All(AllOf { all: items })
            | Condition::Any(AnyOf { any: items })
            | Condition::None(NoneOf { none: items }) => {
                let changed = items.iter_mut().map(|item| self.condition(item));
                changed.fold(false, |any, changed| any | changed)
            }
            Condition::Field(leaf) if leaf.field == TAGS_FIELD => self.leaf(leaf),
            Condition::Field(_) | Condition::Unread(_) => false,
        }
    }

    fn leaf(&self, leaf: &mut FieldCondition) -> bool {
        let values = match &leaf.value {
            serde_json::Value::Array(values) => values.clone(),
            value => vec![value.clone()],
        };
        let mut next = Vec::<serde_json::Value>::new();
        let mut push = |value: serde_json::Value| {
            let key = value.as_str().map(tag_key);
            if key.is_none() || !next.iter().any(|known| known.as_str().map(tag_key) == key) {
                next.push(value);
            }
        };
        let mut found = false;
        for value in values {
            let new = value
                .as_str()
                .and_then(|tag| self.get(tag))
                .cloned()
                .flatten();
            let Some(new) = new else {
                push(value);
                continue;
            };
            found = true;
            match leaf.op.as_str() {
                "is" => push(new.into()),
                "contains" if value.as_str().map(tag_key) == Some(tag_key(&new)) => {
                    push(new.into())
                }
                "contains" => {
                    push(value);
                    push(new.into());
                }
                _ => push(value),
            }
        }
        let next = match (&leaf.value, next.len()) {
            (serde_json::Value::Array(_), _) | (_, 2..) => serde_json::Value::Array(next),
            _ => next.pop().unwrap_or_default(),
        };
        let changed = found && next != leaf.value;
        if changed {
            leaf.value = next;
        }
        changed
    }

    /// 一个仓库动作：每一步的写法，和 Eagle 那边的原文，返回改没改。原文也要改，写回和下次读回来才是新名字。
    ///
    /// 标签删得一个不剩的那一步整个去掉：留着空的会变成「清空标签」。一步都不剩的动作停用。
    pub(in super::super) fn action(&self, action: &mut RepositoryAction) -> bool {
        let mut changed = false;
        let before = action.steps.len();
        action.steps.retain_mut(|step| {
            let slot = match step.config.get("tags") {
                Some(_) => self.slot(&mut step.config, "tags"),
                None => self.metadata_step(&mut step.config),
            };
            changed |= slot != Slot::Same;
            self.raw_step(&mut step.raw);
            slot != Slot::Emptied
        });
        if before > 0 && action.steps.is_empty() {
            action.enabled = false;
        }
        let steps = ["steps", "tasks", "actions", "items"]
            .into_iter()
            .find(|key| action.raw.get(key).is_some())
            .and_then(|key| action.raw.get_mut(key));
        match steps {
            Some(serde_json::Value::Array(steps)) => steps.retain_mut(|step| {
                let slot = self.raw_step(step);
                changed |= slot != Slot::Same;
                slot != Slot::Emptied
            }),
            Some(step) => {
                let slot = self.raw_step(step);
                changed |= slot != Slot::Same;
                if slot == Slot::Emptied {
                    *step = serde_json::json!([]);
                }
            }
            None => {}
        }
        changed
    }

    /// Eagle 的一步。标签写在哪一格，和导入时认的一样。
    fn raw_step(&self, step: &mut serde_json::Value) -> Slot {
        match action_tags_key(step) {
            Some(key) => self.slot(step, key),
            None => self.metadata_step(step),
        }
    }

    /// 改元数据的一步：标签删光了就不再动标签，别的字段照写；只写标签的才算空了。
    fn metadata_step(&self, step: &mut serde_json::Value) -> Slot {
        let metadata = step.get_mut("metadata");
        let Some(metadata) = metadata.filter(|metadata| metadata.is_object()) else {
            return Slot::Same;
        };
        let slot = self.slot(metadata, "tagGroups");
        let fields = metadata.as_object_mut();
        match (slot, fields) {
            (Slot::Emptied, Some(fields)) => {
                fields.remove("tagGroups");
                match fields.is_empty() {
                    true => Slot::Emptied,
                    false => Slot::Changed,
                }
            }
            (slot, _) => slot,
        }
    }

    fn slot(&self, holder: &mut serde_json::Value, key: &str) -> Slot {
        let Some(value) = holder.get_mut(key) else {
            return Slot::Same;
        };
        let Some(next) = self.value(value) else {
            return Slot::Same;
        };
        let emptied = next.as_array().is_some_and(Vec::is_empty);
        *value = next;
        match emptied {
            true => Slot::Emptied,
            false => Slot::Changed,
        }
    }
}

/// 写着标签的一格改成了什么样。
#[derive(Clone, Copy, PartialEq)]
enum Slot {
    Same,
    Changed,
    /// 本来有标签，删得一个不剩。
    Emptied,
}

/// 条件里比标签的字段。
const TAGS_FIELD: &str = "tags";

/// 标签按这个比：不分大小写，和 `tags.normalized_tag` 一样。
pub(in super::super) fn tag_key(tag: &str) -> String {
    tag.trim().to_lowercase()
}

pub(super) fn has_tag(tags: &[String], key: &str) -> bool {
    tags.iter().any(|tag| tag_key(tag) == key)
}

/// 条件树里有没有写着这几个标签中的一个。`contains` 的一段文字正好是标签名才算。
pub(super) fn condition_names(condition: &Condition, keys: &HashSet<String>) -> bool {
    let mut found = false;
    condition.each_field(&mut |leaf| {
        if leaf.field == TAGS_FIELD && matches!(leaf.op.as_str(), "is" | "contains") {
            let values = match &leaf.value {
                serde_json::Value::Array(values) => values.as_slice(),
                value => std::slice::from_ref(value),
            };
            let mut named = values.iter().filter_map(serde_json::Value::as_str);
            found |= named.any(|tag| keys.contains(&tag_key(tag)));
        }
    });
    found
}

/// 仓库动作的哪一步会写这几个标签中的一个。
pub(super) fn action_names(action: &RepositoryAction, keys: &HashSet<String>) -> bool {
    let tags = |step: &RepositoryActionStep| {
        let config = &step.config;
        let mut tags = metadata_tags_from_tag_groups(config.get("tags"));
        let metadata = config.get("metadata").and_then(|map| map.get("tagGroups"));
        tags.extend(metadata_tags_from_tag_groups(metadata));
        tags
    };
    let mut steps = action.steps.iter().flat_map(tags);
    steps.any(|tag| keys.contains(&tag_key(&tag)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn list(tags: &[&str]) -> Vec<String> {
        tags.iter().map(|tag| tag.to_string()).collect()
    }

    fn merge(from: &[&str], into: &str) -> Renames {
        Renames::new(&list(from), Some(into))
    }

    fn delete(tag: &str) -> Renames {
        Renames::new(&list(&[tag]), None)
    }

    #[test]
    fn the_new_name_stands_where_the_old_one_was_and_only_once() {
        let merge = merge(&["角色", "Hero"], "人物");
        for (tags, next) in [
            (&["甲", "角色", "乙"][..], Some(&["甲", "人物", "乙"][..])),
            (&["角色", "乙", "人物"], Some(&["人物", "乙"])),
            (&["HERO ", "角色"], Some(&["人物"])),
            (&["人物", "角色设定"], None),
            (&[], None),
        ] {
            let got = merge.tags(&list(tags));
            assert_eq!(got, next.map(list), "{tags:?}");
            if let Some(got) = got {
                assert_eq!(merge.tags(&got), None, "再来一次不变");
            }
        }
        assert_eq!(delete("乙").tags(&list(&["甲", "乙"])), Some(list(&["甲"])));
        // 只差大小写：换写法，已经是新写法的不动。
        let case = self::merge(&["hero"], "Hero");
        assert_eq!(case.tags(&list(&["hero"])), Some(list(&["Hero"])));
        assert_eq!(case.tags(&list(&["Hero"])), None);
    }

    #[test]
    fn a_nested_tag_value_is_flattened_only_when_it_changes() {
        let nested = json!([{ "tags": ["角色", "甲"] }, "乙"]);
        assert_eq!(
            merge(&["角色"], "人物").value(&nested),
            Some(json!(["人物", "甲", "乙"]))
        );
        assert_eq!(merge(&["丙"], "人物").value(&nested), None);
    }

    #[test]
    fn a_tag_keeps_its_group_and_never_ends_up_in_two() {
        let groups = |all: &[&[&str]]| {
            let group = |(index, tags): (usize, &&[&str])| RepositoryTagGroup {
                tag_group_id: index.to_string(),
                name: index.to_string(),
                tags: list(tags),
            };
            all.iter().enumerate().map(group).collect::<Vec<_>>()
        };
        let cases: [(&[&[&str]], Renames, &[&[&str]]); 6] = [
            // 新名字没有组：站到旧名字的位置。
            (
                &[&["甲", "角色"], &["乙"]],
                merge(&["角色"], "人物"),
                &[&["甲", "人物"], &["乙"]],
            ),
            // 新名字有自己的组：旧的拿掉。
            (
                &[&["角色"], &["人物"]],
                merge(&["角色"], "人物"),
                &[&[], &["人物"]],
            ),
            // 两个旧名字分在两组：跟前面的。
            (
                &[&["角色"], &["主角"]],
                merge(&["主角", "角色"], "人物"),
                &[&["人物"], &[]],
            ),
            // 旧名字在两组都有：都换。
            (
                &[&["角色"], &["角色"]],
                merge(&["角色"], "人物"),
                &[&["人物"], &["人物"]],
            ),
            (
                &[&["甲"], &["hero", "乙"]],
                merge(&["hero"], "Hero"),
                &[&["甲"], &["Hero", "乙"]],
            ),
            (&[&["甲", "乙"]], delete("甲"), &[&["乙"]]),
        ];
        for (before, renames, after) in cases {
            let mut got = groups(before);
            assert!(renames.groups(&mut got), "{before:?}");
            let tags = got.iter().map(|group| group.tags.clone());
            assert_eq!(
                tags.collect::<Vec<_>>(),
                after.iter().map(|tags| list(tags)).collect::<Vec<_>>()
            );
            assert!(!renames.groups(&mut got), "再来一次不变");
        }
        assert!(!merge(&["丙"], "丁").groups(&mut groups(&[&["甲"]])));
    }

    fn rewritten(renames: &Renames, condition: serde_json::Value) -> serde_json::Value {
        let mut condition: Condition = serde_json::from_value(condition).expect("condition");
        renames.condition(&mut condition);
        assert!(!renames.condition(&mut condition), "再来一次不变");
        serde_json::to_value(condition).expect("json")
    }

    #[test]
    fn conditions_follow_the_new_name_at_every_depth() {
        let tag = |op: &str, value: serde_json::Value| json!({ "field": "tags", "op": op, "value": value });
        let merge = merge(&["角色"], "人物");
        let deep = |leaf: serde_json::Value| {
            json!({ "all": [
                { "any": [leaf, { "field": "comment", "op": "is", "value": "角色" }] },
                { "none": [{ "near": "角色" }] }
            ]})
        };
        assert_eq!(
            rewritten(&merge, deep(tag("is", json!("角色")))),
            deep(tag("is", json!("人物")))
        );
        for (before, after) in [
            (
                tag("is", json!(["角色", "人物", "乙"])),
                tag("is", json!(["人物", "乙"])),
            ),
            // 「包含」里的旧名字可能是「角色设定」的一段，留着。
            (
                tag("contains", json!("角色")),
                tag("contains", json!(["角色", "人物"])),
            ),
            (tag("contains", json!("角")), tag("contains", json!("角"))),
            (
                tag("empty", json!(null)),
                json!({ "field": "tags", "op": "empty" }),
            ),
        ] {
            assert_eq!(rewritten(&merge, before), after);
        }
        let case = self::merge(&["hero"], "Hero");
        assert_eq!(
            rewritten(&case, tag("contains", json!("hero"))),
            tag("contains", json!("Hero"))
        );
        let kept = tag("is", json!("角色"));
        assert_eq!(rewritten(&delete("角色"), kept.clone()), kept);
    }

    #[test]
    fn conditions_that_name_a_tag_are_found() {
        let named = |value: serde_json::Value| {
            let condition: Condition = serde_json::from_value(value).expect("condition");
            condition_names(&condition, &HashSet::from(["hero".to_string()]))
        };
        assert!(named(
            json!({ "none": [{ "field": "tags", "op": "is", "value": ["a", "HERO"] }] })
        ));
        assert!(named(
            json!({ "field": "tags", "op": "contains", "value": "hero" })
        ));
        assert!(!named(
            json!({ "field": "tags", "op": "contains", "value": "her" })
        ));
        assert!(!named(
            json!({ "field": "comment", "op": "is", "value": "hero" })
        ));
        assert!(!named(json!({ "tags": "hero" })));
    }

    fn action(raw: serde_json::Value, config: serde_json::Value) -> RepositoryAction {
        serde_json::from_value(json!({
            "actionId": "a", "repoId": "r", "source": "eagle", "sourceActionId": null,
            "name": "整理", "status": "ready", "enabled": true, "unsupportedReason": null,
            "sortOrder": 0, "createdAt": "", "updatedAt": "",
            "raw": { "id": 1, "steps": [raw] },
            "steps": [{
                "stepId": "s", "actionId": "a", "repoId": "r", "stepKind": "", "label": "加角色",
                "status": "ready", "config": config, "raw": raw, "unsupportedReason": null,
                "sortOrder": 0
            }]
        }))
        .expect("action")
    }

    #[test]
    fn action_steps_and_what_eagle_reads_change_together() {
        let merge = merge(&["角色"], "人物");
        for (raw, config, next_raw, next_config) in [
            (
                json!({ "type": "addTags", "value": "角色" }),
                json!({ "tags": ["角色"] }),
                json!({ "type": "addTags", "value": ["人物"] }),
                json!({ "tags": ["人物"] }),
            ),
            (
                json!({ "tags": ["角色", "人物"], "value": "角色" }),
                json!({ "tags": ["角色", "人物"] }),
                json!({ "tags": ["人物"], "value": "角色" }),
                json!({ "tags": ["人物"] }),
            ),
            (
                json!({ "type": "metadata", "metadata": { "tagGroups": ["角色"], "rating": 3 } }),
                json!({ "metadata": { "tagGroups": ["角色"], "rating": 3 } }),
                json!({ "type": "metadata", "metadata": { "tagGroups": ["人物"], "rating": 3 } }),
                json!({ "metadata": { "tagGroups": ["人物"], "rating": 3 } }),
            ),
        ] {
            let mut action = action(raw, config);
            assert!(action_names(&action, &HashSet::from(["角色".to_string()])));
            assert!(merge.action(&mut action));
            assert_eq!(action.steps[0].config, next_config);
            assert_eq!(action.steps[0].raw, next_raw);
            assert_eq!(action.raw, json!({ "id": 1, "steps": [next_raw] }));
            assert!(!merge.action(&mut action));
        }
        // 删掉标签：还有别的就少一个，一个不剩就去掉这一步，一步不剩就停用。
        let gone = delete("角色");
        let mut both = action(
            json!({ "tags": ["角色", "甲"] }),
            json!({ "tags": ["角色", "甲"] }),
        );
        assert!(gone.action(&mut both));
        assert_eq!(both.steps[0].config, json!({ "tags": ["甲"] }));
        assert!(both.enabled);
        let only = json!({ "metadata": { "tagGroups": ["角色"] } });
        for (raw, config) in [
            (json!({ "tags": ["角色"] }), json!({ "tags": ["角色"] })),
            (
                json!({ "type": "metadata", "metadata": { "tagGroups": ["角色"] } }),
                only,
            ),
        ] {
            let mut emptied = action(raw, config);
            assert!(gone.action(&mut emptied));
            assert!(emptied.steps.is_empty() && !emptied.enabled);
            assert_eq!(emptied.raw, json!({ "id": 1, "steps": [] }));
        }
        let rated = json!({ "metadata": { "tagGroups": ["角色"], "rating": 3 } });
        let mut rated = action(rated.clone(), rated);
        assert!(gone.action(&mut rated));
        assert_eq!(
            rated.steps[0].config,
            json!({ "metadata": { "rating": 3 } })
        );
        // 本来就是空的那一步是用户要清空，不动。
        let mut clears = action(json!({ "tags": [] }), json!({ "tags": [] }));
        assert!(!gone.action(&mut clears));
        assert!(clears.enabled && clears.steps.len() == 1);
        // 说明里提到、别的字段里写着的不是标签。
        let comment = json!({ "type": "comment", "comment": "角色" });
        let mut comment = action(comment, json!({ "metadata": { "comment": "角色" } }));
        assert!(!merge.action(&mut comment));
    }
}
