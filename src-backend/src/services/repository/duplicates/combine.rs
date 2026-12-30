//! 看着像的合成一组：只动用户看到的那几张，写的是和多选「合成一组」一样的手动组。

use super::dismissed::as_seen;
use super::similar::combined;
use super::*;

impl RepositoryState {
    /// 先认内容再写，有一张对不上就都不写。已经有几张在同一组里的，并进那一组，不把它拆成两半；
    /// 分在几个组里的不替用户决定，说出是哪几组，什么都不写。
    pub fn combine_similar(
        &self,
        request: CombineRequest,
    ) -> Result<MetadataBatchResponse, String> {
        self.ensure_initialized()?;
        let repo = self.load_repository_record(&request.repo_id)?;
        let connection = self.open_repository_connection(&repo)?;
        as_seen(&connection, &repo.library, &request.seen)?;
        let known = combined(&connection, &repo.library).map_err(db_error)?;
        let joined: HashMap<_, _> = request
            .seen
            .keys()
            .filter_map(|asset_id| Some((known.get(asset_id)?.clone(), asset_id)))
            .collect();
        let mut groups = BTreeMap::new();
        for (id, member) in joined {
            let metadata = load_metadata_map(&connection, member).map_err(db_error)?;
            let group = metadata.get(MANUAL_GROUP_KEY);
            let title = group.and_then(|group| group.get("title")?.as_str());
            groups.insert(id, title.unwrap_or_default().to_string());
        }
        if groups.len() > 1 {
            let titles = groups.values().map(|title| format!("「{title}」"));
            let titles = titles.collect::<Vec<_>>().join("、");
            return Err(format!(
                "这几张已经分在{titles}几组里，没有动。要合在一起，先把其中的组拆开"
            ));
        }
        let (id, title) = match groups.pop_first() {
            Some((id, title)) => (Some(id), title),
            None => (None, request.title),
        };
        self.update_metadata_batch(MetadataBatchRequest {
            repo_id: request.repo_id,
            asset_ids: request.seen.into_keys().collect(),
            rating: None,
            adopt_candidates: false,
            add_tags: Vec::new(),
            remove_tags: Vec::new(),
            patches: Vec::new(),
            group: Some(ManualGroupChange {
                id,
                title: Some(title),
            }),
            source: None,
            link: None,
        })
    }
}
