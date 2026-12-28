//! 整个文件夹算一件：从库的最外层往里，头一个像游戏、软件或项目的文件夹就是，里面的不再另算。
//!
//! 同步时每个文件都会来问一遍，答案按文件夹记着；记着的答案附有当时看过的每一处的修改时间，每一批开始时
//! 核对一次，有变化就重新认。

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};

use momobako_mutsuki_plugin_sdk::disk;
use serde_json::{Map, Value};

pub mod asar;
pub mod bundle;
mod engine;
pub mod game;
pub mod look;
pub mod programs;
pub mod software;
pub use software::program_facts as software_facts;
pub mod web;

use look::{mark, Look, Mark};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Software,
    Game,
    Project,
}

impl Kind {
    pub fn id(self) -> &'static str {
        match self {
            Self::Software => "software",
            Self::Game => "game",
            Self::Project => "project",
        }
    }
}

/// 一个文件夹是什么，主文件是哪个。
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub kind: Kind,
    /// 主文件相对文件夹的路径，用 `/` 分。
    pub lead: String,
    pub engine: Option<&'static str>,
}

impl Found {
    pub fn new(kind: Kind, lead: String, engine: Option<&'static str>) -> Self {
        Self { kind, lead, engine }
    }

    /// 主文件往上几层是这个文件夹，它自己所在的文件夹是一层。
    pub fn levels(&self) -> usize {
        self.lead.split('/').count()
    }
}

/// 这些文件夹里装的是别人的东西或生成的东西，里面的不单独算一件。
const CLOSED: [&str; 8] = [
    "node_modules",
    "site-packages",
    "dist-packages",
    "__pycache__",
    "$recycle.bin",
    "system volume information",
    "steamapps",
    "_commonredist",
];

/// 认一个文件夹。游戏在项目前面，项目在软件前面。
pub fn classify(look: &Look) -> Option<Found> {
    let list = look.list("")?;
    if let Some(found) = bundle::detect(look, &list) {
        return Some(found);
    }
    let project = crate::project::is_one(look, &list);
    if let Some(found) = engine::detect(look, &list, project) {
        return Some(found);
    }
    if project {
        let lead = crate::project::lead(look, &list)?;
        return Some(Found::new(Kind::Project, lead, None));
    }
    software::detect(look, &list).map(|lead| Found::new(Kind::Software, lead, None))
}

struct Known {
    found: Option<Found>,
    seen: Vec<(PathBuf, Mark)>,
    /// 看的时候里面有刚改过的，只在这一批里作数。
    fresh: bool,
    /// 看的时候断开的文件。有的话结论靠不住，和刚改过的一样只在这一批里作数，用的时候把断开重新记下。
    breaks: disk::Breaks,
    /// 在第几批核对过。
    checked: u64,
}

#[derive(Default)]
struct Memory {
    folders: HashMap<PathBuf, Known>,
    /// 记着的修改时间一共多少条。
    marks: usize,
    /// 用户恢复成普通文件夹的主文件，和已经当主文件的。加进新文件后主文件本该换人时，照旧用原来的那个。
    declined: HashSet<PathBuf>,
    /// 文件夹到主文件，和主文件到文件夹。
    leads: HashMap<PathBuf, PathBuf>,
    roots: HashMap<PathBuf, PathBuf>,
}

/// 记这么多就清空重来。
const MAX_KNOWN: usize = 50_000;
const MAX_MARKS: usize = 300_000;

static MEMORY: LazyLock<Mutex<Memory>> = LazyLock::new(Mutex::default);

fn memory() -> std::sync::MutexGuard<'static, Memory> {
    MEMORY.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 发到第几批了。
static BATCHES: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// 这个线程正在做的是第几批。一批从头到尾在一个线程上，几个线程一起做时各认各的。
    static BATCH: Cell<u64> = Cell::new(BATCHES.fetch_add(1, Ordering::Relaxed));
}

/// 新的一批：记着的答案要重新核对。
pub fn new_batch() {
    BATCH.set(BATCHES.fetch_add(1, Ordering::Relaxed));
}

/// 素材上已经写着的 `folderLevels`。没写的也要报：用户可能刚清掉它。
pub fn remember_levels(file: &Path, levels: Option<u64>) {
    let mut memory = memory();
    memory.declined.remove(file);
    if let Some(root) = memory.roots.remove(file) {
        if memory.leads.get(&root).is_some_and(|lead| lead == file) {
            memory.leads.remove(&root);
        }
    }
    match levels {
        None => {}
        Some(0) => {
            memory.declined.insert(file.to_path_buf());
        }
        Some(levels) => {
            let root = file.ancestors().nth(levels.min(64) as usize);
            if let Some(root) = root {
                memory.leads.insert(root.to_path_buf(), file.to_path_buf());
                memory.roots.insert(file.to_path_buf(), root.to_path_buf());
            }
        }
    }
}

/// 这个文件夹有没有别的文件已经当着主文件，或者用户说过不要合成一件。
fn settled(root: &Path, file: &Path) -> bool {
    let (declined, lead) = {
        let memory = memory();
        // 用户拒绝过的文件不多，逐个比。
        let mut declined = memory.declined.iter().filter(|path| path.starts_with(root));
        (declined.next().cloned(), memory.leads.get(root).cloned())
    };
    let other = |path: PathBuf| path != file && disk::is_file(path);
    declined.is_some_and(other) || lead.is_some_and(other)
}

/// 文件夹是什么，记着的还作数就用记着的。
fn verdict(root: &Path) -> Option<Found> {
    let batch = BATCH.get();
    {
        let mut memory = memory();
        if let Some(known) = memory.folders.get_mut(root) {
            if known.checked == batch {
                known.breaks.note_again();
                return known.found.clone();
            }
            if !known.fresh && known.seen.iter().all(|(path, then)| mark(path) == *then) {
                known.checked = batch;
                return known.found.clone();
            }
        }
    }
    let look = Look::new(root);
    let found = classify(&look);
    if look.cut() {
        eprintln!("folder too large to look through: {}", root.display());
    }
    let breaks = disk::breaks();
    let (seen, fresh) = look.finish();
    let mut memory = memory();
    if memory.folders.len() >= MAX_KNOWN || memory.marks >= MAX_MARKS {
        memory.folders.clear();
        memory.marks = 0;
    }
    memory.marks += seen.len();
    let known = Known {
        found: found.clone(),
        seen,
        fresh: fresh || !breaks.is_empty(),
        breaks,
        checked: batch,
    };
    if let Some(old) = memory.folders.insert(root.to_path_buf(), known) {
        memory.marks -= old.seen.len().min(memory.marks);
    }
    found
}

/// 一个文件属于哪个整的文件夹。`path` 是它在库里的路径，库的最外层不算文件夹。
pub fn work_of(path: &str, absolute: &Path) -> Option<(PathBuf, Found)> {
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    for depth in 1..parts.len() {
        let name = parts[depth - 1];
        // 隐藏文件夹和里面都是别人东西的文件夹，到这里为止。
        if name.starts_with('.') || CLOSED.contains(&name.to_lowercase().as_str()) {
            return None;
        }
        let root = absolute.ancestors().nth(parts.len() - depth)?;
        // Electron 软件的 `resources/app` 里也有 package.json，那不是谁的项目。
        let packed = depth > 1 && parts[depth - 2].eq_ignore_ascii_case("resources");
        match verdict(root) {
            Some(found) if packed && found.kind == Kind::Project => {}
            Some(found) => return Some((root.to_path_buf(), found)),
            None => {}
        }
    }
    None
}

/// 已经是主文件的内容变了：里面后来加了更像主文件的，也还是它，不然标签、评分都留在换下来的那个上面。
fn kept_lead(root: &Path, found: &Found, absolute: &Path) -> Option<Found> {
    memory().leads.get(root).filter(|lead| *lead == absolute)?;
    let inside = absolute.strip_prefix(root).ok()?;
    let lead = inside.iter().map(|part| part.to_str());
    let lead = lead.collect::<Option<Vec<_>>>()?.join("/");
    Some(Found::new(found.kind, lead, found.engine))
}

/// 主文件要写的字段；不是主文件的什么都不写。
pub fn fields(root: &Path, found: &Found, absolute: &Path) -> Map<String, Value> {
    let look = Look::new(root);
    let kept = kept_lead(root, found, absolute);
    let found = kept.as_ref().unwrap_or(found);
    if look.path(&found.lead) != absolute || settled(root, absolute) {
        return Map::new();
    }
    let mut fields = match found.kind {
        Kind::Project => crate::project::fields(&look),
        Kind::Game => game::facts(&look, found).fields(),
        Kind::Software => software::facts(&look, &found.lead).fields(),
    };
    fields.insert("libraryKind".into(), found.kind.id().into());
    fields.insert("folderLevels".into(), found.levels().into());
    if found.kind == Kind::Game {
        // 引擎的名字也是筛选项，不带版本。
        if let Some(engine) = found.engine {
            fields.insert("engine".into(), engine.into());
        }
    }
    fields
}
