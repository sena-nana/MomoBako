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
//! 3 不管隔着几层，写着的路径指到哪就是哪。一条引用没对上去处（作者电脑上的完整路径、文件挪过地方），或者说不准是几个里的
//! 哪一个时，不能当作没有引用：附近叫这个名字的都算可能用着，和 4 一样是猜的。
//!
//! 4 的附近是同一个文件夹、上面两层和并列的文件夹。
//!
//! 手动合成的组跟着并过去，不算。一组里每份都在同一套里的，2 和 5 不算：并完那一套还有一份。

use super::references::{
    self, path_key, Library, Reader, Reading, Readings, Reference, Sight, Written,
};
use super::*;
use crate::services::repository::entry_list::list_everything;
use crate::services::repository::sync_neighbours::folder_of;
use crate::services::repository::whole_folder::{ancestors, name_of};

/// 猜的时候往上看几层文件夹。
const LEVELS_ABOVE: usize = 2;
/// 列一次最多等这么久去读引用，没读完的先按读不出算，后台接着读。
const READING_WAIT: Duration = Duration::from_secs(2);
/// 同一份最多记几个用着它的：说得出一个不是它自己的就够。
const MOST_USERS: usize = 2;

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
    /// 引用都读过了。没有时后台还在读，过一会儿再问更全。
    pub(super) complete: bool,
    /// 能读引用却没看全的，不知道它们用没用着这里的。
    pub(super) unseen: Option<UnseenFiles>,
}

/// 谁用着要看的那几份。
#[derive(Default)]
struct Users {
    /// 写着用到它的，按 [`path_key`]。
    written: HashMap<String, Vec<User>>,
    /// 有一条引用没对上去处、名字又一样的，按 [`path_key`]。
    likely: HashMap<String, Vec<User>>,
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
        let mut readers = Vec::new();
        let mut found = Self {
            whole: WholeFolders::load(connection, &repo.library, kinds)?,
            sets: HashMap::new(),
            members: HashMap::new(),
            folders: HashMap::new(),
            users: Users::default(),
            complete: true,
            unseen: None,
        };
        let rows = list_everything(connection, repo, kinds, &found.whole)?;
        let names: HashSet<_> = copies.iter().map(|path| path_key(name_of(path))).collect();
        let library = Library::of(&names, rows.iter().map(|row| row.path.as_str()));
        for row in rows {
            let folder = folder_of(&row.path).to_string();
            let reading = readings.of(&row.extension);
            if let Some(reading) = reading {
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
        (found.users, found.complete, found.unseen) =
            Users::load(repo, connection, copies, readers, &names, &library)?;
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
        mut readers: Vec<Reader>,
        names: &HashSet<String>,
        library: &Library,
    ) -> Result<(Self, bool, Option<UnseenFiles>), rusqlite::Error> {
        let mut found = Self::default();
        // 和重复的在同一个大文件夹里的先读，等不及读完时先知道的是最可能的。
        let top = |path: &str| path.split_once('/').map(|(top, _)| top.to_string());
        let tops: HashSet<_> = copies.iter().map(|path| top(path)).collect();
        let far = |reader: &Reader| !tops.contains(&top(&reader.path));
        // 同一个文件夹里的挨着，一样的引用不用重复看。
        readers.sort_by_cached_key(|reader| {
            let folder = folder_of(&reader.path).to_string();
            (reader.reading != Reading::Guess, far(reader), folder)
        });
        let copies: HashSet<_> = copies.iter().map(|path| path_key(path)).collect();
        let read = references::read_all(repo, connection, &readers, names, READING_WAIT)?;
        let mut unseen: Option<UnseenFiles> = None;
        let mut followed = Followed::default();
        for (reader, sight) in readers.into_iter().zip(read.sights) {
            let folder = folder_of(&reader.path);
            let user = User {
                name: name_of(&reader.path).to_string(),
                asset_id: reader.asset_id,
            };
            if matches!(sight, Sight::Unseen) {
                let files = unseen.get_or_insert_with(|| UnseenFiles {
                    count: 0,
                    name: user.name.clone(),
                });
                files.count += 1;
            }
            let Sight::Seen(seen) = sight else {
                found.guess(folder, &user);
                continue;
            };
            // 有认不出的名字时，认得出的照算，认不出的按放在一起的猜。
            if seen.unsure {
                found.guess(folder, &user);
            }
            followed.enter(folder);
            for id in seen.references.ids() {
                let reference = read.references.get(id).filter(|_| followed.needs(id));
                if let Some(reference) = reference {
                    found.follow(folder, reference, library, &copies, &user);
                }
            }
        }
        Ok((found, read.complete, unseen))
    }

    /// 不知道它用着哪几个，放在一起的都可能。
    fn guess(&mut self, folder: &str, user: &User) {
        if !folder.is_empty() {
            let above = folder_of(folder).to_string();
            note(&mut self.guessed_inside, above, user);
        }
        note(&mut self.guessed, folder.to_string(), user);
    }

    /// 一条引用指着哪几份。指得准的是写着的；说不准是哪个的、没对上去处的按名字算可能的。
    fn follow(
        &mut self,
        folder: &str,
        reference: &Reference,
        library: &Library,
        copies: &HashSet<String>,
        user: &User,
    ) {
        let named = |name: &String| !library.called(name).is_empty();
        if !reference.iter().any(|one| one.names.iter().any(named)) {
            return;
        }
        let mut lost = Vec::new();
        let mut reached = HashSet::new();
        for one in reference {
            let targets = references::targets(folder, &one.written, library);
            if targets.is_empty() {
                lost.push(one);
            }
            let users = match targets.len() {
                1 => &mut self.written,
                _ => &mut self.likely,
            };
            for path in targets {
                reached.insert(name_of(&path).to_string());
                if copies.contains(&path) {
                    note(users, path, user);
                }
            }
        }
        for one in lost {
            // 同一处的另一种读法已经找到了这个名字的，这种读法就是读错了。
            for name in one.names.iter().filter(|name| !reached.contains(*name)) {
                let near = library.called(name).iter().filter(|path| {
                    copies.contains(*path) && is_near(&path_key(folder), path, &one.written)
                });
                for path in near {
                    note(&mut self.likely, path.clone(), user);
                }
            }
        }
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
        let likely = self.likely.get(&path_key(&picture.path));
        if let Some(user) = likely.into_iter().flatten().find(another) {
            return Some(part_of(user, PartLink::Beside));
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

/// 一个文件夹里哪几条引用已经看过几次了。同一个文件夹里一样的引用指着一样的几份，看过 [`MOST_USERS`] 个文件的就够了；
/// 几千页互相链接时，几千万条里只有几千条要真的去对。
#[derive(Default)]
struct Followed {
    folder: String,
    times: HashMap<u32, usize>,
}

impl Followed {
    fn enter(&mut self, folder: &str) {
        if self.folder != folder {
            self.folder = folder.to_string();
            self.times.clear();
        }
    }

    /// 这个文件的这一条还要不要看。
    fn needs(&mut self, id: u32) -> bool {
        let times = self.times.entry(id).or_default();
        *times += 1;
        *times <= MOST_USERS
    }
}

fn note(users: &mut HashMap<String, Vec<User>>, at: String, user: &User) {
    let users = users.entry(at).or_default();
    let known = users.iter().any(|known| known.asset_id == user.asset_id);
    if !known && users.len() < MOST_USERS {
        users.push(user.clone());
    }
}

/// 没对上去处的引用写在 `folder` 里，同名的 `path` 算不算在附近：上面两层里面的都算，碰到最外层时只算同一个大文件夹里的，
/// 和放得浅的。写着的最后两段都对得上的，多远都算。
fn is_near(folder: &str, path: &str, written: &Written) -> bool {
    let below = |folder: &str| {
        let inside = path.strip_prefix(folder);
        inside.is_some_and(|inside| inside.starts_with('/'))
    };
    let mut above = std::iter::once(folder).chain(ancestors(folder));
    let near = match above.nth(LEVELS_ABOVE) {
        Some(above) => below(above),
        None => {
            let top = folder.split('/').next().filter(|top| !top.is_empty());
            top.is_some_and(below) || !folder_of(path).contains('/')
        }
    };
    near || written.spellings().iter().any(|text| {
        let text = path_key(text).replace('\\', "/");
        let mut parts = text.rsplitn(3, '/');
        let (name, above) = (parts.next(), parts.next());
        let tail = name
            .zip(above)
            .filter(|(_, above)| !above.is_empty() && !above.starts_with('.'));
        tail.is_some_and(|(name, above)| {
            let path = path
                .strip_suffix(name)
                .and_then(|path| path.strip_suffix('/'));
            path.is_some_and(|path| path == above || path.ends_with(&format!("/{above}")))
        })
    })
}
