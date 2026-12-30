//! 并排比时画出来的那几张。一组太大时一次只画一部分，动手也只动画出来的：没画出来的、画好以后才扫到的都不带上。

use std::collections::BTreeMap;

use crate::backend::services::repository::{DuplicatePicture, SimilarGroup};

/// 一次最多画几张。再多也看不过来，剩下的处理完这几张再画。
pub(super) const SHOWN: usize = 24;

/// 画出来的一组，动作带着它走，不照到时候的列表算。
#[derive(Clone, Debug, PartialEq)]
pub struct Drawn(Vec<DrawnPicture>);

/// 画出来的一张。`content_key` 是当时的内容，后端照它认有没有换过。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct DrawnPicture {
    pub asset_id: String,
    pub path: String,
    pub filename: String,
    content_key: String,
}

impl Drawn {
    pub(in crate::shell) fn of(group: &SimilarGroup) -> Self {
        let members = drawn(group).iter();
        let members = members.map(|member| DrawnPicture {
            asset_id: member.asset_id.clone(),
            path: member.path.clone(),
            filename: member.filename.clone(),
            content_key: member.content_key.clone(),
        });
        Self(members.collect())
    }

    pub(super) fn pictures(&self) -> &[DrawnPicture] {
        &self.0
    }

    /// 每张当时的内容，按编号。
    pub(super) fn seen(&self) -> BTreeMap<String, String> {
        let pictures = self.0.iter();
        let seen = pictures.map(|picture| (picture.asset_id.clone(), picture.content_key.clone()));
        seen.collect()
    }
}

/// 一组里画的几张。
pub(super) fn drawn(group: &SimilarGroup) -> &[DuplicatePicture] {
    &group.members[..group.members.len().min(SHOWN)]
}
