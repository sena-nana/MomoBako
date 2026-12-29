//! 一份是不是成套东西里的：一样的两份各在一套里时，移走一份会把那一套拆散（模型的贴图、整个工程、两部作品同一张封面）。
//!
//! 只看通用的声明，不认类型名，按这个次序：
//!
//! 1. 在当一件素材的文件夹里（类型声明了 `wholeFolder`）；
//! 2. 是自动成组的成员（类型声明了 `group`），专辑、系列、分卷；
//! 3. 旁边或者上面的文件夹里有按相对路径取旁边文件的（插件声明了 `nearbyFiles`，或者宿主自己画的网页），它可能用着这份；
//! 4. 文件夹里只有一套，这份和它放在一起，比如封面。
//!
//! 手动合成的组跟着并过去，不算。一组里每份都在同一套里的，2 和 4 不算：并完那一套还有一份。

use super::*;
use crate::services::repository::entry_list::list_everything;
use crate::services::repository::sync_neighbours::folder_of;
use crate::services::repository::whole_folder::{ancestors, name_of};

/// 宿主自己打开、里面写着旁边文件的格式。
const HOST_NEARBY: [&str; 4] = ["html", "htm", "md", "markdown"];

/// 往上看几层文件夹：贴图常放在旁边的 `textures` 里。
const LEVELS_ABOVE: usize = 2;

/// 一套自动成组的。
struct Set {
    title: String,
    count: usize,
}

/// 取旁边文件的那个素材。
struct User {
    asset_id: String,
    name: String,
}

/// 库里有哪几套。
pub(super) struct Sets {
    whole: WholeFolders,
    sets: HashMap<String, Set>,
    /// 素材编号到它那一套。
    members: HashMap<String, String>,
    /// 文件夹里有成员的只有一套时是哪套，不止一套的是空的。
    folders: HashMap<String, Option<String>>,
    /// 每个文件夹里取旁边文件的有哪些。
    users: HashMap<String, Vec<User>>,
}

impl Sets {
    /// 列一遍整个库。只在真的有重复的时候用。
    pub(super) fn load(
        state: &RepositoryState,
        repo: &RepositoryRecord,
        connection: &Connection,
        kinds: &Arc<AssetKinds>,
    ) -> Result<Self, rusqlite::Error> {
        let mut nearby = plugin_catalog(&state.root).nearby_extensions();
        nearby.extend(HOST_NEARBY.map(str::to_string));
        let mut found = Self {
            whole: WholeFolders::load(connection, &repo.library, kinds)?,
            sets: HashMap::new(),
            members: HashMap::new(),
            folders: HashMap::new(),
            users: HashMap::new(),
        };
        for row in list_everything(connection, repo, kinds, &found.whole)? {
            let folder = folder_of(&row.path).to_string();
            if nearby.contains(&row.extension.to_ascii_lowercase()) {
                found.users.entry(folder.clone()).or_default().push(User {
                    asset_id: row.asset_id.clone(),
                    name: name_of(&row.path).to_string(),
                });
            }
            let Some((key, title)) = row.seed.as_ref().and_then(|seed| seed.automatic()) else {
                continue;
            };
            let set = found.sets.entry(key.to_string()).or_insert_with(|| Set {
                title: title.to_string(),
                count: 0,
            });
            set.count += 1;
            found
                .folders
                .entry(folder)
                .and_modify(|only| {
                    if only.as_deref() != Some(key) {
                        *only = None;
                    }
                })
                .or_insert_with(|| Some(key.to_string()));
            found.members.insert(row.asset_id, key.to_string());
        }
        // 只有一个成员的不成一套。
        let sets = &mut found.sets;
        sets.retain(|_, set| set.count > 1);
        found.members.retain(|_, key| sets.contains_key(key));
        for only in found.folders.values_mut() {
            *only = only.take().filter(|key| sets.contains_key(key));
        }
        Ok(found)
    }

    /// 给一组的每份写上它在哪一套里。
    pub(super) fn mark(&self, copies: &mut [SameCopy]) {
        let keys: Vec<_> = copies
            .iter()
            .map(|copy| self.set_of(&copy.picture))
            .collect();
        let together = keys.iter().all(|key| key.is_some() && *key == keys[0]);
        for (copy, key) in copies.iter_mut().zip(keys) {
            let picture = &copy.picture;
            copy.part_of = self.folder(picture).or_else(|| {
                let member = self.members.contains_key(&picture.asset_id);
                let set = || {
                    let key = key.filter(|_| !together)?;
                    Some(PartOf {
                        id: key.to_string(),
                        name: self.sets[key].title.clone(),
                    })
                };
                match member {
                    true => set().or_else(|| self.user(picture)),
                    false => self.user(picture).or_else(set),
                }
            });
        }
    }

    /// 当一件素材的文件夹。
    fn folder(&self, picture: &DuplicatePicture) -> Option<PartOf> {
        let folder = self.whole.holding(&picture.path)?;
        Some(PartOf {
            id: format!("folder:{folder}"),
            name: name_of(folder).to_string(),
        })
    }

    /// 它自己是成员的那一套，或者它的文件夹里唯一的一套。
    fn set_of(&self, picture: &DuplicatePicture) -> Option<&str> {
        if let Some(key) = self.members.get(&picture.asset_id) {
            return Some(key);
        }
        let folder = folder_of(&picture.path);
        // 最外层什么都放，不算专门放一套的。
        let only = self.folders.get(folder).filter(|_| !folder.is_empty());
        only.and_then(Option::as_deref)
    }

    /// 可能用着它的那个素材：同一层的，或者上面两层里的。最外层的只管同一层，不然整个库都算它的。
    fn user(&self, picture: &DuplicatePicture) -> Option<PartOf> {
        let own = folder_of(&picture.path);
        let above = ancestors(&picture.path).filter(|folder| *folder != own && !folder.is_empty());
        std::iter::once(own)
            .chain(above.take(LEVELS_ABOVE))
            .filter_map(|folder| self.users.get(folder))
            .flatten()
            .find(|user| user.asset_id != picture.asset_id)
            .map(|user| PartOf {
                id: user.asset_id.clone(),
                name: user.name.clone(),
            })
    }
}
