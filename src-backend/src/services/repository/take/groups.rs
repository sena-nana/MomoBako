//! 整组取用：请求里只有组的标识，成员在这里现查，换成要取的文件和文件夹。
//!
//! 导出时每组放进以组名命名的文件夹，和导出一个文件夹一样；备给剪贴板和拖放时交成员自己。代表整个文件夹的交那个
//! 文件夹，层级留着。同一个文件只取一次：先是单独选的，再照组的先后；已经包在别的文件夹里的不再另取。

use super::super::grouping::load_members;
use super::*;

/// 一起放的几项。
pub(super) struct Parcel {
    /// 组名，导出时放进这个文件夹。没有时各放各的。
    pub(super) name: Option<String>,
    pub(super) items: Vec<TakeItem>,
}

/// 要取的全部东西。已经空了的组记进 `failed`。
pub(super) fn parcels(
    state: &RepositoryState,
    request: &TakeRequest,
    failed: &mut Vec<TakeFailure>,
) -> Result<Vec<Parcel>, String> {
    let loose = Parcel {
        name: None,
        items: request.items.clone(),
    };
    let Some(chosen) = &request.groups else {
        return Ok(vec![loose]);
    };
    let mut parcels = vec![loose];
    for group in load_members(state, &request.repo_id, chosen)? {
        if group.count == 0 {
            failed.push(TakeFailure {
                path: group.label,
                reason: "这一组里已经没有文件了".to_string(),
            });
            continue;
        }
        // 整组就是一个文件夹时，不在外面再套一层。
        let folder = group.count == 1
            && group
                .items
                .iter()
                .any(|item| item.asset.work_folder.is_some());
        let items = group.items.into_iter().map(|item| TakeItem {
            path: match item.asset.work_folder {
                Some(folder) => folder.path,
                None => item.asset.path,
            },
            asset_id: None,
            download: None,
        });
        parcels.push(Parcel {
            name: (!folder).then_some(group.label),
            items: items.collect(),
        });
    }
    keep_once(&mut parcels);
    parcels.retain(|parcel| !parcel.items.is_empty());
    Ok(parcels)
}

/// 重复的和已经包在别的文件夹里的去掉，次序不变。
fn keep_once(parcels: &mut [Parcel]) {
    let all = parcels
        .iter()
        .flat_map(|parcel| &parcel.items)
        .map(|item| item.path.clone())
        .collect::<HashSet<_>>();
    let mut taken = HashSet::new();
    for parcel in parcels {
        parcel.items.retain(|item| {
            let above = std::iter::successors(item.path.rsplit_once('/'), |(above, _)| {
                above.rsplit_once('/')
            });
            let mut above = above.map(|(above, _)| above);
            !above.any(|folder| all.contains(folder)) && taken.insert(item.path.clone())
        });
    }
}
