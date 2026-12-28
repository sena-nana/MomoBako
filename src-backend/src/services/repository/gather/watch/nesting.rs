//! 资源库都在哪，一个文件夹、一个文件是不是和它们套在一起。
//!
//! 收集口从库外搬东西、移走原文件以前都要问：原文件其实就在库里的话，「移走」删掉的是用户唯一的一份。

use super::*;

/// 这台电脑上登记过的资源库，连同没接上的盘里的。
pub(in super::super::super) struct Libraries(Vec<Library>);

struct Library {
    name: String,
    places: Vec<PathBuf>,
}

impl Libraries {
    pub(in super::super::super) fn load(state: &RepositoryState) -> Result<Self, String> {
        let known = state.list_repositories_without_asset_counts()?;
        let libraries = known
            .into_iter()
            // 只在网上的资源库没有文件夹。
            .filter(|repository| Path::new(&repository.path).is_absolute())
            .map(|repository| Library {
                places: places(Path::new(&repository.path)),
                name: repository.name,
            });
        Ok(Self(libraries.collect()))
    }

    /// 这个文件夹在哪个资源库里面、外面，或者就是它。
    pub(in super::super::super) fn nested_with(&self, folder: &Path) -> Option<String> {
        self.holding(folder)
            .or_else(|| self.find(folder, |library, folder| library.starts_with(folder)))
    }

    /// 这样东西在哪个资源库里。没登记的也认：往上哪一级有资源库自己的数据，那一级就是资源库。
    pub(in super::super) fn holding(&self, path: &Path) -> Option<String> {
        let known = self.find(path, |library, path| path.starts_with(library));
        known.or_else(|| {
            let real = real(path).unwrap_or_else(|_| path.to_path_buf());
            let library = real.ancestors().find(|folder| is_library(folder))?;
            Some(infer_repository_name(library))
        })
    }

    fn find(&self, path: &Path, nested: fn(&Path, &Path) -> bool) -> Option<String> {
        let wanted = places(path);
        let found = self.0.iter().find(|library| {
            let mut places = library.places.iter();
            places.any(|library| wanted.iter().any(|path| nested(library, path)))
        });
        found.map(|library| library.name.clone())
    }
}

/// 里面放着资源库自己的数据。
pub(super) fn is_library(folder: &Path) -> bool {
    repository_meta_dir(folder).is_dir() || legacy_repository_meta_dir(folder).is_dir()
}

/// 真正指着的地方。
fn real(path: &Path) -> Result<PathBuf, String> {
    #[cfg(test)]
    if test_support::is_on_other_volume(path) {
        return Ok(path.to_path_buf());
    }
    canonicalize_local_path(path)
}

/// 一条路径写下来的样子和真正指着的地方，不分大小写。盘没接上、文件夹没了时，顺着还在的那几级上级找。
fn places(path: &Path) -> Vec<PathBuf> {
    let mut found = vec![path.to_path_buf()];
    let real = path.ancestors().find_map(|above| {
        let real = real(above).ok()?;
        Some(match path.strip_prefix(above) {
            Ok(rest) if !rest.as_os_str().is_empty() => real.join(rest),
            _ => real,
        })
    });
    found.extend(real);
    let mut found = found
        .iter()
        .map(|path| PathBuf::from(operation::folded(&path.to_string_lossy())))
        .collect::<Vec<_>>();
    found.dedup();
    found
}

/// 这个地方在哪个盯着的文件夹里，还没有的地方也认。暂停的规则也算：继续以后，这段时间里多出来的会被收走。
pub(in super::super::super) fn watching(
    state: &RepositoryState,
    path: &Path,
) -> Result<Option<PathBuf>, String> {
    let wanted = places(path);
    let rules = Ledger::open(state)?.rules()?.into_iter();
    let mut sources = rules.map(|rule| rule.source);
    Ok(sources.find(|source| {
        let source = places(source);
        let mut source = source.iter();
        source.any(|source| wanted.iter().any(|path| path.starts_with(source)))
    }))
}

/// 资源库多了一个，或者换了地方：马上看一遍规则，套在一起的当场停下，规则那里会说明。
pub(in super::super::super) fn libraries_changed(state: &RepositoryState) {
    let nested = || -> Result<Vec<String>, String> {
        let libraries = Libraries::load(state)?;
        let rules = Ledger::open(state)?.rules()?;
        let nested = rules
            .into_iter()
            .filter(|rule| libraries.nested_with(&rule.source).is_some());
        Ok(nested.map(|rule| rule.rule_id).collect())
    };
    match nested() {
        Ok(rules) if rules.is_empty() => {}
        Ok(rules) => log(
            "warn",
            "watchNested",
            "盯着的文件夹和资源库套在一起了，停下不收。",
            serde_json::json!({ "ruleIds": rules }),
        ),
        // 每一轮收以前都会重查，这里没查成不要紧。
        Err(error) => log(
            "warn",
            "nestingCheckFailed",
            "没能核对盯着的文件夹和资源库有没有套在一起。",
            serde_json::json!({ "error": error }),
        ),
    }
    state.watching.look_again();
}
