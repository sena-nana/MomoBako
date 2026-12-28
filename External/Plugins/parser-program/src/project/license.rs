//! 从许可文件的正文认出是哪种许可，写成短名。

use crate::folder::look::{Listing, Look};

pub fn is_file(name: &str) -> bool {
    let name = name.to_lowercase();
    let start = ["license", "licence", "copying", "unlicense"];
    start.iter().any(|start| name.starts_with(start)) || name.starts_with("许可")
}

pub fn of_folder(look: &Look, list: &Listing) -> Option<String> {
    let mut files = list.files.iter().filter(|name| is_file(name)).take(4);
    files
        .find_map(|name| recognise(&look.text(name)?))
        .map(String::from)
}

/// 各许可独有的话，长的、特殊的在前。
fn recognise(text: &str) -> Option<&'static str> {
    // 换行和空格各家不一样，先统一。
    let text = text
        .split_whitespace()
        .take(3000)
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let has = |words: &str| text.contains(words);
    let version = |name: &str| {
        let start = text.find(name)?;
        let near: String = text[start..].chars().take(name.len() + 40).collect();
        ["3", "2"]
            .into_iter()
            .find(|number| near.contains(&format!("version {number}")))
    };
    // 全文里列着能一起用的几种 GPL，要先认它。
    if text
        .find("mozilla public license")
        .is_some_and(|at| at < 200)
        && has("2.0")
    {
        return Some("MPL-2.0");
    }
    if has("gnu affero general public license")
        && !has("gnu general public license version 2")
        && version("gnu affero general public license") == Some("3")
    {
        return Some("AGPL-3.0");
    }
    if let Some(number) = version("gnu lesser general public license") {
        return Some(if number == "3" {
            "LGPL-3.0"
        } else {
            "LGPL-2.1"
        });
    }
    if let Some(number) = version("gnu general public license") {
        return Some(if number == "3" { "GPL-3.0" } else { "GPL-2.0" });
    }
    if has("apache license") && has("version 2.0") {
        return Some("Apache-2.0");
    }
    if has("this is free and unencumbered software released into the public domain") {
        return Some("Unlicense");
    }
    if has("cc0 1.0 universal") {
        return Some("CC0-1.0");
    }
    if has("boost software license") {
        return Some("BSL-1.0");
    }
    if has("redistribution and use in source and binary forms") {
        return Some(if has("neither the name") {
            "BSD-3-Clause"
        } else {
            "BSD-2-Clause"
        });
    }
    if has("permission is hereby granted, free of charge, to any person obtaining a copy") {
        return Some("MIT");
    }
    if has("permission to use, copy, modify, and/or distribute this software for any purpose") {
        return Some("ISC");
    }
    if has("this software is provided 'as-is', without any express or implied warranty") {
        return Some("Zlib");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::recognise;

    /// MPL 全文的 1.12 节列着三种 GPL，不能认成它们。
    #[test]
    fn mozilla_text_that_lists_the_gpl_is_still_mozilla() {
        let text = "Mozilla Public License Version 2.0\n==================\n\n1. Definitions\n\n\
            1.12. \"Secondary License\"\n    means either the GNU General Public License, \
            Version 2.0, the GNU Lesser General Public License, Version 2.1, the GNU Affero \
            General Public License, Version 3.0, or any later versions of those licenses.";
        assert_eq!(recognise(text), Some("MPL-2.0"));
        let agpl = "GNU AFFERO GENERAL PUBLIC LICENSE\n Version 3, 19 November 2007";
        assert_eq!(recognise(agpl), Some("AGPL-3.0"));
    }
}
