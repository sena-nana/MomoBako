//! 元数据草稿的保存、补丁应用、冲突采纳与保存结果处理。

use super::*;

impl InspectState {
    pub(super) fn save_metadata(&mut self) {
        if self.saving {
            eprintln!("Nana 元数据保存进行中");
            return;
        }
        if self.virtual_asset || self.asset_id.is_none() {
            eprintln!("Nana 当前素材不能编辑元数据");
            return;
        }
        if !self.dirty() {
            return;
        }
        let Some(repo_id) = self.repo_id.clone() else {
            eprintln!("Nana 保存元数据没有活动仓库");
            return;
        };
        let asset_id = self.asset_id.clone().unwrap_or_default();
        let metadata = self.draft.to_metadata_map(&self.baseline);
        self.saving = true;
        self.error.clear();
        self.in_flight = Some(SaveInFlight {
            asset: AssetKey::new(&repo_id, &asset_id),
            sent: self.draft.clone(),
            baseline: self.baseline.clone(),
            expected_version: self.expected_version,
            tags_written: metadata.contains_key("tagGroups"),
        });
        self.effects.push(InspectEffect::SaveMetadata {
            repo_id,
            asset_id,
            expected_version: self.expected_version,
            metadata,
        });
    }

    /// 按原始 JSON 类型给当前素材写一组元数据（ASMR 候选的应用、导入和抓取结果），并立刻保存，
    /// 编辑器里还没存的改动一起写出去。
    ///
    /// `asset_id` 必须还是正在看的素材，补丁不会落到别的文件上。编辑器四个输入的键不收（记日志跳过）。
    /// 上一次保存还在路上时补丁先进草稿，结果回来以后接着保存（见 [`MetadataDraft::rebase`]）。
    /// 拒绝写入时返回给用户看的原因。
    pub(crate) fn apply_metadata_patch(
        &mut self,
        asset_id: &str,
        patch: BTreeMap<String, Value>,
    ) -> Result<(), String> {
        if self.asset_id.as_deref() != Some(asset_id) {
            eprintln!("Nana 元数据补丁的素材已经不是当前文件：{asset_id}");
            return Err("当前文件已经换了，没有写入".into());
        }
        if self.virtual_asset {
            eprintln!("Nana 虚拟素材不能写元数据补丁：{asset_id}");
            return Err("虚拟条目不能写元数据".into());
        }
        if !self.conflict.is_empty() {
            eprintln!("Nana 元数据冲突未处理，补丁不写入：{asset_id}");
            return Err("版本冲突，先采用服务器版本再写入".into());
        }
        for (key, value) in patch {
            let key = key.trim().to_string();
            if key.is_empty() || EDITABLE_METADATA.contains(&key.as_str()) {
                eprintln!("Nana 元数据补丁跳过编辑器自己的字段：{key}");
                continue;
            }
            self.draft.custom.insert(key, value);
        }
        self.timers.clear_metadata();
        if !self.saving && !self.held() {
            self.save_metadata();
        }
        Ok(())
    }

    /// 正在看的素材正随一批一起写。
    pub(in super::super) fn held(&self) -> bool {
        let current = self.current_asset();
        let hold = self.batch_hold.as_ref().zip(current);
        hold.is_some_and(|(hold, asset)| hold.covers(&asset))
    }

    /// 这些素材要一起写。写完并读回新的版本号以前，其中哪个打开着都不能编辑，不带着旧版本号撞出冲突；
    /// 别的素材照常。正在看的这个还有没存好的改动时不开始，返回给用户看的原因。`repo_id` 是这些素材所在的资源库。
    pub(in super::super) fn begin_batch_write(
        &mut self,
        repo_id: &str,
        asset_ids: BTreeSet<String>,
    ) -> Result<(), String> {
        let hold = BatchHold {
            repo_id: repo_id.to_string(),
            asset_ids,
            reloading: false,
            retried: false,
            failed: false,
        };
        let current = self
            .current_asset()
            .is_some_and(|asset| hold.covers(&asset));
        if current && (self.saving || self.dirty() || !self.conflict.is_empty()) {
            return Err("刚才的修改还没存好，存好再试一次".into());
        }
        self.batch_hold = Some(hold);
        Ok(())
    }

    /// `repo_id` 的这一批写完了；手上停着的是别的资源库的就不动。`reloading` 是正在看的、写成了的素材，已经排了重读，只有它要等详情回来才放开。
    pub(in super::super) fn end_batch_write(&mut self, repo_id: &str, reloading: Option<&str>) {
        let hold = self.batch_hold.as_mut();
        let Some(hold) = hold.filter(|hold| hold.repo_id == repo_id) else {
            return;
        };
        if let Some(asset_id) = reloading {
            hold.asset_ids = BTreeSet::from([asset_id.to_string()]);
            hold.reloading = true;
            return;
        }
        self.batch_hold = None;
        self.save_pending();
    }

    /// 等着的重读回来了：放开编辑器。等的时候补进草稿的候选照新的版本号接着存。
    pub(super) fn settle_batch_write(&mut self, detail: &AssetDetail) {
        let asset = AssetKey::of(&detail.summary);
        let waited = |hold: &BatchHold| hold.reloading && hold.covers(&asset);
        if !self.batch_hold.as_ref().is_some_and(waited) {
            return;
        }
        self.batch_hold = None;
        if self.viewing(&asset) && self.dirty() {
            let server = MetadataDraft::from_detail(detail);
            self.draft = self.draft.rebase(&self.baseline, &server);
            self.baseline = server;
            self.expected_version = detail.summary.version;
            self.history.note(detail);
            self.save_pending();
        }
    }

    /// 重新打开了文件：上次写完没读回新版本号的，这份详情就是新的，放开编辑器。
    pub(super) fn settle_reopened(&mut self, detail: &AssetDetail) {
        if self.batch_hold.as_ref().is_some_and(|hold| hold.failed) {
            self.settle_batch_write(detail);
        }
    }

    /// 重读没读成：再读一次。还不成就不放开，免得拿旧版本号保存撞出冲突，返回给用户看的原因。
    /// 已经换到别的资源库（`repo_id` 是现在这个）就不用等了：再打开那个文件时会重新读。
    pub(super) fn retry_batch_reload(&mut self, repo_id: Option<&str>) -> Option<&'static str> {
        let left = |hold: &BatchHold| Some(hold.repo_id.as_str()) != repo_id;
        if self.batch_hold.as_ref().is_some_and(left) {
            self.batch_hold = None;
            return None;
        }
        let waiting = |hold: &&mut BatchHold| hold.reloading && !hold.failed;
        let hold = self.batch_hold.as_mut().filter(waiting)?;
        let asset_id = hold.asset_ids.first().cloned();
        if let (false, Some(repo_id), Some(asset_id)) = (hold.retried, repo_id, asset_id) {
            hold.retried = true;
            self.queue_refresh_asset(repo_id.to_string(), asset_id);
            return None;
        }
        hold.failed = true;
        Some("写好了，但没读回最新的信息，重新打开这个文件再修改")
    }

    /// 编辑器换成这份详情里的值。
    ///
    /// 换选时发出去的保存还没回来，又回到了那个素材：这份详情多半是保存以前读的，照它写会把刚写的改动盖回旧的。
    /// 这时接着用发出时的草稿、基线和版本号，和没离开过一样，等保存的结果来换新：存好了换成服务器的，撞了版本照样
    /// 分得清两边改的是不是同一项。
    pub(super) fn take_detail(&mut self, detail: &AssetDetail) {
        let same = |flight: &&SaveInFlight| flight.asset == AssetKey::of(&detail.summary);
        if let Some(flight) = self.in_flight.as_ref().filter(same) {
            self.draft = flight.sent.clone();
            self.baseline = flight.baseline.clone();
            self.expected_version = flight.expected_version;
            return;
        }
        let draft = MetadataDraft::from_detail(detail);
        self.expected_version = detail.summary.version;
        self.baseline = draft.clone();
        self.draft = draft;
    }

    /// 读回了正在看的文件的详情，`before` 是在这以前编辑器里的素材。没有没保存的改动时照详情写。
    ///
    /// 有改动时留着用户动过的，其余换成详情里的：
    /// - 这时才第一次读到（`before` 没有）：改动是在不知道原来写着什么的时候做的，把加的、减的标签和改过的字段
    ///   并到服务器的值上，不拿当时看到的空白当原值。
    /// - 原来就是这个素材：同一项两边都改过时留着原来的版本号，保存时照样报冲突。
    /// - 原来是别的素材：草稿不是给它的，丢掉。
    pub(super) fn take_detail_under(&mut self, before: Option<&AssetKey>, detail: &AssetDetail) {
        let asset = AssetKey::of(&detail.summary);
        let saving = |flight: &SaveInFlight| flight.asset == asset;
        if !self.dirty() || self.in_flight.as_ref().is_some_and(saving) {
            if !self.dirty() || before != Some(&asset) {
                self.take_detail(detail);
            }
            return;
        }
        match before {
            None => {
                let server = MetadataDraft::from_detail(detail);
                self.draft = self.draft.rebase(&self.baseline, &server);
                self.baseline = server;
                self.expected_version = detail.summary.version;
            }
            Some(before) if *before == asset => {
                if !self.merge_server(detail) {
                    eprintln!(
                        "Nana 正在改的那一项别处也改过，等保存时再报：{}",
                        asset.asset_id
                    );
                }
            }
            Some(before) => {
                eprintln!(
                    "Nana 草稿是给 {} 的，不写进 {}",
                    before.asset_id, asset.asset_id
                );
                self.take_detail(detail);
            }
        }
    }

    pub(super) fn adopt_conflict(&mut self) {
        let Some(detail) = self.conflict_detail.clone() else {
            return;
        };
        self.history.note(&detail);
        self.take_detail(&detail);
        self.conflict.clear();
        self.conflict_detail = None;
        self.error.clear();
    }

    /// 保存结果。结果按 `in_flight` 认素材：
    /// - 是正在看的素材：成功时换上服务器的版本和元数据，发出以后才写进草稿的改动留着并接着保存。
    /// - 换选前写出去的上一个素材：不动当前素材的草稿、冲突和预览，当前素材等着写的补丁接着保存。
    ///
    /// 冲突是保存期间别处也写过这个素材，常见的是同步重读了文件。两边改的不是同一项时并起来重新保存；
    /// 同一项两边都改过才算真的冲突：正在看的留住草稿、给「采用服务器版本」，上一个素材的写进 `error`，由状态区报出来。
    pub(super) fn note_metadata_result(&mut self, outcome: &str, detail: AssetDetail) {
        self.saving = false;
        let asset = AssetKey::of(&detail.summary);
        let asset_id = &asset.asset_id;
        let flight = self.in_flight.take();
        let flight = flight.filter(|flight| flight.asset == asset);
        if outcome != "success" && outcome != "conflict" {
            self.note_metadata_error(format!("元数据结果无法识别：{outcome}"));
            return;
        }
        if !self.viewing(&asset) {
            eprintln!("Nana 收到别的素材的元数据保存结果：{asset_id}（{outcome}）");
            if outcome == "conflict" && self.resend_merged(flight, &detail) {
                return;
            }
            self.save_pending();
            if outcome == "conflict" {
                self.error = format!("「{}」版本冲突，修改没有写入", detail.summary.filename);
            }
            return;
        }
        if outcome == "conflict" {
            if self.merge_server(&detail) {
                eprintln!("Nana 元数据版本变了，改的不是同一项，并起来重新保存：{asset_id}");
                self.save_pending();
                return;
            }
            eprintln!("Nana 元数据版本冲突：{asset_id}");
            self.conflict = "版本冲突，未写入".into();
            self.conflict_detail = Some(detail);
            return;
        }
        self.history.note(&detail);
        let server = MetadataDraft::from_detail(&detail);
        self.draft = match flight {
            Some(flight) => self.draft.rebase(&flight.sent, &server),
            None => server.clone(),
        };
        self.baseline = server;
        self.expected_version = detail.summary.version;
        self.virtual_asset = detail.summary.is_virtual;
        self.local_absolute_path = detail.summary.local_absolute_path.clone();
        self.conflict.clear();
        self.conflict_detail = None;
        self.error.clear();
        self.save_pending();
    }

    /// 把别处写进来的改动并进正在编辑的草稿，换上新的版本号。同一项两边都改过时什么都不动，返回假。
    pub(super) fn merge_server(&mut self, detail: &AssetDetail) -> bool {
        let server = MetadataDraft::from_detail(detail);
        if self.draft.collides(&self.baseline, &server) {
            return false;
        }
        self.draft = self.draft.rebase(&self.baseline, &server);
        self.baseline = server;
        self.expected_version = detail.summary.version;
        self.history.note(detail);
        true
    }

    /// 换选前写出去的素材撞了版本：能并就照新的版本号重新发，返回发没发。
    fn resend_merged(&mut self, flight: Option<SaveInFlight>, detail: &AssetDetail) -> bool {
        let Some(flight) = flight else {
            return false;
        };
        let server = MetadataDraft::from_detail(detail);
        if flight.sent.collides(&flight.baseline, &server) {
            return false;
        }
        let sent = flight.sent.rebase(&flight.baseline, &server);
        let metadata = sent.to_metadata_map(&server);
        if metadata.is_empty() {
            self.save_pending();
            return true;
        }
        self.saving = true;
        self.in_flight = Some(SaveInFlight {
            asset: flight.asset.clone(),
            sent,
            baseline: server,
            expected_version: detail.summary.version,
            tags_written: metadata.contains_key("tagGroups"),
        });
        self.effects.push(InspectEffect::SaveMetadata {
            repo_id: flight.asset.repo_id,
            asset_id: flight.asset.asset_id,
            expected_version: detail.summary.version,
            metadata,
        });
        true
    }

    /// 保存失败。失败的是换选前的上一个素材时，当前素材等着写的补丁照常写出去；失败的是当前素材时
    /// 草稿留着，不立刻重试（同样的原因多半还会失败），下一次编辑再自动保存。
    pub(super) fn note_metadata_error(&mut self, error: String) {
        eprintln!("Nana 保存元数据失败：{error}");
        self.saving = false;
        let flight = self.in_flight.take();
        if flight.is_some_and(|flight| !self.viewing(&flight.asset)) {
            self.save_pending();
        }
        self.error = error;
    }

    /// 上一次保存回来以后，当前素材的草稿里还有没写出去的改动（保存期间补进来的补丁或编辑）时接着保存。
    /// 冲突没处理，或者正随一批一起写时不发，免得带着旧版本号再撞一次。
    pub(super) fn save_pending(&mut self) {
        if self.dirty() && self.conflict.is_empty() && !self.held() {
            self.save_metadata();
        }
    }

    /// 这条保存结果回来以后要重读哪个仓库的摘要：成功写进了标签组的保存，后端重排了这个素材的索引标签，
    /// 侧栏「未标签」计数、更多条件和标签菜单的候选都要跟着变。要在归约这条结果之前问，归约会收掉 `in_flight`。
    pub(in super::super) fn retagged_repository(&self, message: &InspectMessage) -> Option<String> {
        let InspectMessage::MetadataSaved(Ok((outcome, detail))) = message else {
            return None;
        };
        let retagged = outcome == "success"
            && self.in_flight.as_ref().is_some_and(|flight| {
                flight.asset == AssetKey::of(&detail.summary) && flight.tags_written
            });
        retagged.then(|| detail.summary.repo_id.clone())
    }
}

impl BatchHold {
    fn covers(&self, asset: &AssetKey) -> bool {
        self.repo_id == asset.repo_id && self.asset_ids.contains(&asset.asset_id)
    }
}

impl MetadataDraft {
    pub(super) fn from_detail(detail: &AssetDetail) -> Self {
        let metadata = &detail.metadata;
        Self {
            rating: support::metadata_rating(metadata),
            comment: support::metadata_string(metadata, "comment")
                .or_else(|| support::metadata_string(metadata, "note"))
                .unwrap_or_default(),
            link: support::metadata_string(metadata, "link").unwrap_or_default(),
            tags: support::metadata_tags(metadata).unwrap_or_else(|| detail.summary.tags.clone()),
            custom: metadata
                .iter()
                .filter(|entry| !EDITABLE_METADATA.contains(&entry.key.as_str()))
                .map(|entry| (entry.key.clone(), entry.value.clone()))
                .collect(),
        }
    }

    /// 保存请求的元数据：只写和 `baseline` 不同的，也就是这次改过的。后端按键覆盖写入，没动过的不回写：
    /// 旧格式的标签组（`{ label, tags }`）不会因为只改了评分就被改写成展平的字符串，小数评分、只有旧键 note 的注释
    /// 也照原样留着；补丁写进来的字段按原始 JSON 类型写，数组和数字不会变成字符串。
    pub(super) fn to_metadata_map(&self, baseline: &MetadataDraft) -> BTreeMap<String, Value> {
        let mut metadata = BTreeMap::new();
        if self.rating != baseline.rating {
            metadata.insert("rating".into(), Value::from(self.rating));
        }
        if self.comment != baseline.comment {
            metadata.insert(
                "comment".into(),
                Value::String(self.comment.trim().to_string()),
            );
        }
        if self.link != baseline.link {
            metadata.insert("link".into(), Value::String(self.link.trim().to_string()));
        }
        if self.tags != baseline.tags {
            metadata.insert(
                "tagGroups".into(),
                Value::Array(self.tags.iter().cloned().map(Value::String).collect()),
            );
        }
        for (key, value) in &self.custom {
            if baseline.custom.get(key) != Some(value) {
                metadata.insert(key.clone(), value.clone());
            }
        }
        metadata
    }

    /// 从同一份 `base` 改起，有没有哪一项这里和 `server` 都改了，而且改得不一样。
    pub(super) fn collides(&self, base: &MetadataDraft, server: &MetadataDraft) -> bool {
        fn both<T: PartialEq>(now: T, base: T, server: T) -> bool {
            now != base && server != base && now != server
        }
        both(self.rating, base.rating, server.rating)
            || both(&self.comment, &base.comment, &server.comment)
            || both(&self.link, &base.link, &server.link)
            || both(&self.tags, &base.tags, &server.tags)
            || self
                .custom
                .iter()
                .any(|(key, value)| both(Some(value), base.custom.get(key), server.custom.get(key)))
    }

    /// 保存成功以后的新草稿：以服务器读回的 `server` 为底，只留下发出（`sent`）以后草稿里又改过的字段。
    ///
    /// 算法：评分、注释、链接逐个比，现在的值和发出时不同就用现在的，否则用服务器的；标签见 [`Self::rebase_tags`]；补丁字段按键同样比，
    /// 发出以后新写的键或改过的值留下。这样保存期间补进来的候选不会被这次结果冲掉，也不会把服务器整理过的值
    /// （例如去掉首尾空白的注释）换回旧的。
    pub(super) fn rebase(&self, sent: &MetadataDraft, server: &MetadataDraft) -> MetadataDraft {
        fn pick<T: Clone + PartialEq>(now: &T, sent: &T, server: &T) -> T {
            if now != sent {
                now.clone()
            } else {
                server.clone()
            }
        }
        let mut custom = server.custom.clone();
        for (key, value) in &self.custom {
            if sent.custom.get(key) != Some(value) {
                custom.insert(key.clone(), value.clone());
            }
        }
        MetadataDraft {
            rating: pick(&self.rating, &sent.rating, &server.rating),
            comment: pick(&self.comment, &sent.comment, &server.comment),
            link: pick(&self.link, &sent.link, &server.link),
            tags: self.rebase_tags(&sent.tags, &server.tags),
            custom,
        }
    }

    /// 标签按一个个来并：服务器上的为底，去掉这里删的，再接上这里加的。
    fn rebase_tags(&self, sent: &[String], server: &[String]) -> Vec<String> {
        if self.tags.as_slice() == sent {
            return server.to_vec();
        }
        if sent == server {
            return self.tags.clone();
        }
        let removed = |tag: &&String| sent.contains(tag) && !self.tags.contains(tag);
        let kept = server.iter().filter(|tag| !removed(tag)).cloned();
        let mut tags = kept.collect::<Vec<_>>();
        for tag in self.tags.iter().filter(|tag| !sent.contains(tag)) {
            if !tags.contains(tag) {
                tags.push(tag.clone());
            }
        }
        tags
    }
}
