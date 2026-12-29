//! 一份是不是成套东西里的，或者正被别的文件用着：移走以后那一套、那个文件会缺东西（模型的贴图、整个工程、两部作品同一张
//! 封面、网页里的图）。
//!
//! 只看通用的声明，不认类型名，按这个次序：
//!
//! 1. 在当一件素材的文件夹里（类型声明了 `wholeFolder`）；
//! 2. 是自动成组的成员（类型声明了 `group`），专辑、系列、分卷；
//! 3. 附近有文件写着用到它（见 [`references`]，读的是真的引用）；
//! 4. 附近有会用到旁边文件、又读不出是哪几个的，它可能用着这份；
//! 5. 文件夹里只有一套，这份和它放在一起，比如封面。
//!
//! 附近是同一个文件夹、上面两层、并列的文件夹；写着引用的还看下一层，最外层下面的也算，因为不是猜的。
//!
//! 手动合成的组跟着并过去，不算。一组里每份都在同一套里的，2 和 5 不算：并完那一套还有一份。

use std::collections::BTreeSet;

use super::references::{self, path_key, Reader, Readings};
use super::*;
use crate::services::repository::entry_list::list_everything;
use crate::services::repository::sync_neighbours::folder_of;
use crate::services::repository::whole_folder::{ancestors, name_of};

/// 往上看几层文件夹。
const LEVELS_ABOVE: usize = 2;

/// 一套自动成组的。
struct Set {
    title: String,
    count: usize,
}

/// 用着别的文件的那个素材。
#[derive(Clone)]
struct User {
    asset_id: String,
    name: String,
}

/// 库里有哪几套，要看的那几份各被谁用着。
pub(super) struct Sets {
    whole: WholeFolders,
    sets: HashMap<String, Set>,
    /// 素材编号到它那一套。
    members: HashMap<String, String>,
    /// 文件夹里有成员的只有一套时是哪套，不止一套的是空的。
    folders: HashMap<String, Option<String>>,
    users: Users,
}

/// 谁用着要看的那几份。
#[derive(Default)]
struct Users {
    /// 写着用到它的，按 [`path_key`]。
    written: HashMap<String, Vec<User>>,
    /// 读不出引用的，各在哪个文件夹。
    guessed: HashMap<String, Vec<User>>,
    /// 同上，按上一层的文件夹。
    guessed_inside: HashMap<String, Vec<User>>,
}

impl Sets {
    /// 列一遍整个库，再读那几份附近的文件。`copies` 是要看的那几份的路径，只在真的有重复的时候用。
    pub(super) fn load(
        state: &RepositoryState,
        repo: &RepositoryRecord,
        connection: &Connection,
        kinds: &Arc<AssetKinds>,
        copies: &[&str],
    ) -> Result<Self, rusqlite::Error> {
        let readings = Readings::load(state);
        let nearby = Nearby::of(copies);
        let mut readers = Vec::new();
        let mut found = Self {
            whole: WholeFolders::load(connection, &repo.library, kinds)?,
            sets: HashMap::new(),
            members: HashMap::new(),
            folders: HashMap::new(),
            users: Users::default(),
        };
        for row in list_everything(connection, repo, kinds, &found.whole)? {
            let folder = folder_of(&row.path).to_string();
            let reading = readings.of(&row.extension);
            if let Some(reading) = reading.filter(|_| nearby.holds(&folder)) {
                readers.push(Reader {
                    asset_id: row.asset_id.clone(),
                    path: row.path.clone(),
                    reading: reading.clone(),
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
        found.users = Users::load(repo, connection, copies, readers)?;
        Ok(found)
    }

    /// 给一组的每份写上它在哪一套里、被谁用着。
    pub(super) fn mark<'a>(&self, copies: impl Iterator<Item = &'a mut DuplicatePicture>) {
        let copies: Vec<_> = copies.collect();
        let keys: Vec<_> = copies.iter().map(|copy| self.set_of(copy)).collect();
        let together = keys.iter().all(|key| key.is_some() && *key == keys[0]);
        for (picture, key) in copies.into_iter().zip(keys) {
            let part_of = self.folder(picture).or_else(|| {
                let member = self.members.contains_key(&picture.asset_id);
                let set = || {
                    let key = key.filter(|_| !together)?;
                    Some(PartOf {
                        id: key.to_string(),
                        name: self.sets[key].title.clone(),
                        link: PartLink::Member,
                    })
                };
                match member {
                    true => set().or_else(|| self.users.of(picture)),
                    false => self.users.of(picture).or_else(set),
                }
            });
            picture.part_of = part_of;
        }
    }

    /// 当一件素材的文件夹。
    fn folder(&self, picture: &DuplicatePicture) -> Option<PartOf> {
        let folder = self.whole.holding(&picture.path)?;
        Some(PartOf {
            id: format!("folder:{folder}"),
            name: name_of(folder).to_string(),
            link: PartLink::Member,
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
}

impl Users {
    fn load(
        repo: &RepositoryRecord,
        connection: &Connection,
        copies: &[&str],
        readers: Vec<Reader>,
    ) -> Result<Self, rusqlite::Error> {
        let mut found = Self::default();
        let wanted: HashSet<_> = copies.iter().map(|path| path_key(path)).collect();
        // 笔记里只写名字的，附近叫这个名字的都算。
        let mut named = HashMap::<_, Vec<_>>::new();
        for path in &wanted {
            named.entry(name_of(path)).or_default().push(path);
        }
        let read = references::read_all(repo, connection, &readers)?;
        for (reader, written) in readers.into_iter().zip(read) {
            let folder = folder_of(&reader.path);
            let user = User {
                name: name_of(&reader.path).to_string(),
                asset_id: reader.asset_id,
            };
            let Some(written) = written else {
                if !folder.is_empty() {
                    let above = folder_of(folder).to_string();
                    let inside = found.guessed_inside.entry(above).or_default();
                    inside.push(user.clone());
                }
                let beside = found.guessed.entry(folder.to_string()).or_default();
                beside.push(user);
                continue;
            };
            let mut used = BTreeSet::new();
            for written in written.iter() {
                let targets = references::targets(folder, written);
                used.extend(targets.into_iter().filter(|path| wanted.contains(path)));
                let name = written.bare_note().map(path_key);
                let same = name.and_then(|name| named.get(name.as_str()));
                let same = same.into_iter().flatten().filter(|path| {
                    let path: &str = path;
                    Nearby::of(&[path]).holds(&path_key(folder))
                });
                used.extend(same.map(|path| path.to_string()));
            }
            for path in used {
                found.written.entry(path).or_default().push(user.clone());
            }
        }
        Ok(found)
    }

    /// 用着它的，写着的在前，没有写着的再看可能用着的。
    fn of(&self, picture: &DuplicatePicture) -> Option<PartOf> {
        let another = |user: &&User| user.asset_id != picture.asset_id;
        let part_of = |user: &User, link| PartOf {
            id: user.asset_id.clone(),
            name: user.name.clone(),
            link,
        };
        let written = self.written.get(&path_key(&picture.path));
        if let Some(user) = written.into_iter().flatten().find(another) {
            return Some(part_of(user, PartLink::Uses));
        }
        let own = folder_of(&picture.path);
        // 最外层什么都放，只管同一层，不然整个库都算它的。
        let above = ancestors(&picture.path)
            .filter(|folder| *folder != own)
            .take(LEVELS_ABOVE)
            .filter_map(|folder| self.guessed.get(folder));
        let around = Some(folder_of(own)).filter(|above| !above.is_empty());
        let around = around.and_then(|above| self.guessed_inside.get(above));
        let near = self.guessed.get(own).into_iter().chain(above).chain(around);
        let user = near.flatten().find(another)?;
        Some(part_of(user, PartLink::Beside))
    }
}

/// 那几份附近的文件夹，别处的文件不用读。
struct Nearby {
    /// 它们自己的和上面两层的。
    own: HashSet<String>,
    /// 这些文件夹下一层的都算：并列的，和放在它们里面的。
    above: HashSet<String>,
}

impl Nearby {
    fn of(copies: &[&str]) -> Self {
        let (mut own, mut above) = (HashSet::new(), HashSet::new());
        for path in copies {
            let folder = folder_of(path);
            own.insert(folder.to_string());
            above.insert(folder.to_string());
            above.insert(folder_of(folder).to_string());
            let higher = ancestors(path)
                .chain([""])
                .filter(|higher| *higher != folder);
            own.extend(higher.take(LEVELS_ABOVE).map(str::to_string));
        }
        Self { own, above }
    }

    fn holds(&self, folder: &str) -> bool {
        self.own.contains(folder) || (!folder.is_empty() && self.above.contains(folder_of(folder)))
    }
}
