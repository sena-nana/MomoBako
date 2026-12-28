//! RAR 的目录，和里面的链接指向哪。
//!
//! 直接用 RARLAB 的库，不经过 `unrar` 包好的接口：它不说哪些条目是链接，中文密码也交不对。库会照着建出真的链接，
//! 能指到临时目录外面，所以符号链接不取；硬链接和「相同文件存为引用」换成去取它指的那个文件。
//!
//! 库只收路径，自己打开文件，读到一半断开 SDK 的 `disk` 记不到；只靠出错以后再看一眼文件读不读得动来分。

use std::collections::BTreeMap;
use std::os::raw::{c_char, c_int, c_uint};
use std::path::Path;

use unrar_sys as native;

use crate::container::Refusal;
use crate::directory::{Listing, RawEntry};
use crate::job::Ticket;
use crate::names;
use crate::stamp;

/// 库用的宽字符：Windows 上是 UTF-16，别处一个字一个。
#[cfg(windows)]
type Wide = u16;
#[cfg(not(windows))]
type Wide = u32;

/// 链接指向的路径最多这么长。
const NAME_LENGTH: usize = 4096;
/// `RedirType`：0 不是链接，1 到 3 是各种符号链接，4 是硬链接，5 是引用。
const SYMBOLIC: std::ops::RangeInclusive<c_uint> = 1..=3;

/// 库里的 `RARHeaderDataEx`。`unrar_sys` 里的那个没有按一字节对齐，注释以后的字段都错开了，读不到 `RedirType`。
#[repr(C, packed)]
struct Header {
    names: [c_char; 1024],
    names_wide: [Wide; 1024],
    file: [c_char; 1024],
    file_wide: [Wide; 1024],
    /// 标志、大小、系统、校验、时间、版本、方法和属性。
    facts: [c_uint; 11],
    comment: *mut c_char,
    /// 注释的三个长度、字典大小、校验类型。
    more_facts: [c_uint; 5],
    hash: [c_char; 32],
    redirection: c_uint,
    target: *mut Wide,
    target_length: c_uint,
    /// 目录标志、三个时间、几个长名字和预留的。
    rest: [c_uint; 1024],
}

/// 库要的路径写法，末尾带 0。
#[cfg(any(target_os = "linux", target_os = "netbsd"))]
fn native_path(path: &Path) -> Vec<u8> {
    let bytes = path.as_os_str().as_encoded_bytes().iter().copied();
    bytes.chain([0]).collect()
}
#[cfg(windows)]
fn native_path(path: &Path) -> Vec<Wide> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain([0]).collect()
}
#[cfg(not(any(target_os = "linux", target_os = "netbsd", windows)))]
fn native_path(path: &Path) -> Vec<Wide> {
    wide(&path.to_string_lossy())
}

fn wide_text(buffer: &[Wide]) -> String {
    let end = buffer.iter().position(|unit| *unit == 0);
    let text = &buffer[..end.unwrap_or(buffer.len())];
    #[cfg(windows)]
    return String::from_utf16_lossy(text);
    #[cfg(not(windows))]
    text.iter()
        .map(|unit| char::from_u32(*unit).unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// 库回头来问的时候要用的。
struct Caller<'a> {
    /// 末尾带 0。
    password: Option<Vec<Wide>>,
    ticket: &'a Ticket,
}

/// 库来要密码、要下一卷，或者交来一段解好的内容。交回 -1 是不给、停下。
///
/// 密码按宽字符交：`RARSetPassword` 只收系统编码的字节，中文密码在 Windows 和 Linux 上都会变成别的字。
extern "C" fn answer(
    message: native::UINT,
    caller: native::LPARAM,
    first: native::LPARAM,
    second: native::LPARAM,
) -> c_int {
    // 安全：`caller` 是打开时交出去的那个，和句柄一起活着，库只在我们调它的时候回来问。
    let caller = unsafe { &*(caller as *const Caller) };
    match message {
        native::UCM_NEEDPASSWORDW => {
            let room = usize::try_from(second).unwrap_or(0);
            match caller.password.as_ref().filter(|text| text.len() <= room) {
                Some(password) => {
                    // 安全：库给的地方有 `room` 个字那么大。
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            password.as_ptr(),
                            first as *mut Wide,
                            password.len(),
                        );
                    }
                    1
                }
                None => -1,
            }
        }
        native::UCM_NEEDPASSWORD => -1,
        // 下一卷不在旁边。
        native::UCM_CHANGEVOLUME | native::UCM_CHANGEVOLUMEW if second == native::RAR_VOL_ASK => -1,
        native::UCM_PROCESSDATA => {
            caller.ticket.add(u64::try_from(second).unwrap_or(0));
            if caller.ticket.check().is_ok() {
                1
            } else {
                -1
            }
        }
        _ => 0,
    }
}

/// 库的错误码。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fault(c_int);

impl Fault {
    fn password(self) -> bool {
        matches!(
            self.0,
            native::ERAR_MISSING_PASSWORD | native::ERAR_BAD_PASSWORD
        )
    }

    pub fn reason(self) -> String {
        match self.0 {
            native::ERAR_EOPEN => "RAR 后面还有卷不在".into(),
            native::ERAR_ECREATE | native::ERAR_EWRITE => {
                format!("写不出文件（RAR 错误 {}）", self.0)
            }
            code => format!("RAR 已损坏（错误 {code}）"),
        }
    }
}

/// 读到的一个条目头。
struct Found {
    item: RawEntry,
    redirection: c_uint,
    target: String,
}

/// 打开着的 RAR，用完就关。先 [`Rar::advance`] 读一个头，再 [`Rar::skip`]、[`Rar::write`] 或 [`Rar::test`]，这样一个个
/// 往后走；出过错就不能再用了。
pub struct Rar<'a> {
    handle: *const native::Handle,
    flags: c_uint,
    header: Box<Header>,
    target: Vec<Wide>,
    _caller: Box<Caller<'a>>,
}

impl Drop for Rar<'_> {
    fn drop(&mut self) {
        // 安全：打开成功才有它，只关这一次。
        unsafe { native::RARCloseArchive(self.handle) };
    }
}

impl<'a> Rar<'a> {
    fn open(
        path: &Path,
        password: Option<&str>,
        mode: c_uint,
        ticket: &'a Ticket,
    ) -> Result<Self, Fault> {
        let password = password.map(|text| wide(text));
        let caller = Box::new(Caller { password, ticket });
        let path = native_path(path);
        let mut data = native::OpenArchiveDataEx::new(path.as_ptr().cast(), mode);
        data.callback = Some(answer);
        data.user_data = &raw const *caller as native::LPARAM;
        // 安全：`path` 和 `data` 活到打开完，`caller` 跟着句柄走。
        let handle = unsafe { native::RAROpenArchiveEx(&mut data) };
        if handle.is_null() {
            return Err(Fault(data.open_result as c_int));
        }
        let rar = Self {
            handle,
            flags: data.flags,
            // 安全：全是数字和指针，全 0 就是文档要的初值。
            header: Box::new(unsafe { std::mem::zeroed::<Header>() }),
            target: vec![0; NAME_LENGTH],
            _caller: caller,
        };
        match data.open_result as c_int {
            native::ERAR_SUCCESS => Ok(rar),
            code => Err(Fault(code)),
        }
    }

    /// 打开来解压。
    pub fn extracting(
        path: &Path,
        password: Option<&str>,
        ticket: &'a Ticket,
    ) -> Result<Self, Fault> {
        Self::open(path, password, native::RAR_OM_EXTRACT, ticket)
    }

    /// 读下一个头，交回还有没有。
    pub fn advance(&mut self) -> Result<bool, Fault> {
        self.target.fill(0);
        self.header.redirection = 0;
        self.header.target = self.target.as_mut_ptr();
        self.header.target_length = self.target.len() as c_uint;
        // 安全：`header` 按库的布局摆，比库的大；`target` 够它说的那么长。
        let read = unsafe {
            native::RARReadHeaderEx(
                self.handle,
                (&raw mut *self.header).cast::<native::HeaderDataEx>(),
            )
        };
        match read {
            native::ERAR_SUCCESS => Ok(true),
            native::ERAR_END_ARCHIVE => Ok(false),
            code => Err(Fault(code)),
        }
    }

    /// 刚读到的头写着什么。
    fn found(&self) -> Found {
        // 按一字节对齐，先抄出来再用。
        let (name, facts) = (self.header.file_wide, self.header.facts);
        let [flags, _, _, low, high, _, _, time, ..] = facts;
        Found {
            item: RawEntry {
                name: wide_text(&name).into_bytes(),
                size: u64::from(high) << 32 | u64::from(low),
                directory: flags & native::RHDF_DIRECTORY != 0,
                encrypted: flags & native::RHDF_ENCRYPTED != 0,
                modified: stamp::dos((time >> 16) as u16, time as u16),
            },
            redirection: self.header.redirection,
            target: wide_text(&self.target),
        }
    }

    pub fn skip(&mut self) -> Result<(), Fault> {
        self.process(native::RAR_SKIP, None)
    }

    /// 解一遍，不写出来。
    pub fn test(&mut self) -> Result<(), Fault> {
        self.process(native::RAR_TEST, None)
    }

    pub fn write(&mut self, output: &Path) -> Result<(), Fault> {
        self.process(native::RAR_EXTRACT, Some(output))
    }

    fn process(&mut self, operation: c_int, output: Option<&Path>) -> Result<(), Fault> {
        let output = output.map(native_path);
        let output = output
            .as_ref()
            .map_or(std::ptr::null(), |output| output.as_ptr());
        #[cfg(any(target_os = "linux", target_os = "netbsd"))]
        let process = native::RARProcessFile;
        #[cfg(not(any(target_os = "linux", target_os = "netbsd")))]
        let process = native::RARProcessFileW;
        // 安全：路径活到调用完，库只读它。
        match unsafe { process(self.handle, operation, std::ptr::null(), output.cast()) } {
            native::ERAR_SUCCESS => Ok(()),
            code => Err(Fault(code)),
        }
    }
}

/// 宽字符写法，末尾带 0。
fn wide(text: &str) -> Vec<Wide> {
    #[cfg(windows)]
    let units = text.encode_utf16();
    #[cfg(not(windows))]
    let units = text.chars().map(u32::from);
    units.chain([0]).collect()
}

/// 一个 RAR 的目录。
pub struct RarListing {
    pub items: Vec<RawEntry>,
    pub solid: bool,
    /// 换成去取别的条目的，和换成哪个。
    pub same_as: BTreeMap<usize, usize>,
}

pub fn list(path: &Path, password: Option<&str>, ticket: &Ticket) -> Result<RarListing, Refusal> {
    let asked = |wrong| Refusal::Password {
        wrong,
        names_hidden: true,
    };
    let mut rar = match Rar::open(path, password, native::RAR_OM_LIST, ticket) {
        Ok(rar) => rar,
        Err(fault) if fault.password() => return Err(asked(password.is_some())),
        Err(fault) => return Err(Refusal::Failed(fault.reason())),
    };
    let solid = rar.flags & native::ROADF_SOLID != 0;
    let hidden = rar.flags & native::ROADF_ENCHEADERS != 0;
    let refusal = |fault: Fault| match fault.password() {
        true => asked(password.is_some()),
        // 文件名加了密又给错密码时，老格式解出来是乱的，报成「已损坏」。
        false if hidden && password.is_some() => asked(true),
        false => Refusal::Failed(fault.reason()),
    };
    let mut listing = Listing::default();
    let mut links = Vec::new();
    while rar.advance().map_err(refusal)? {
        ticket.check()?;
        let found = rar.found();
        links.push((found.redirection, found.target));
        listing
            .push(found.item)
            .map_err(|error| Refusal::Failed(format!("读取失败（{error}）")))?;
        rar.skip().map_err(refusal)?;
    }
    // 坏文件也会被库当成空包列出来，不报错。
    if listing.items.is_empty() {
        return Err(Refusal::Failed("没有读到任何文件，可能已损坏".into()));
    }
    let mut items = listing.items;
    let same_as = settle_links(&mut items, &links);
    Ok(RarListing {
        items,
        solid,
        same_as,
    })
}

/// 引用换成它指的那个条目，大小也跟它一样；符号链接和指不到的名字清空，不列出来，和 TAR 一样。
fn settle_links(items: &mut [RawEntry], links: &[(c_uint, String)]) -> BTreeMap<usize, usize> {
    let mut same_as = BTreeMap::new();
    if links.iter().all(|(kind, _)| *kind == 0) {
        return same_as;
    }
    let path = |name: &str| names::clean(name).unwrap_or_default();
    let files = links.iter().zip(items.iter()).enumerate();
    let files = files.filter(|(_, ((kind, _), item))| *kind == 0 && !item.directory);
    let files = files.map(|(index, (_, item))| (path(&String::from_utf8_lossy(&item.name)), index));
    let files = files.collect::<BTreeMap<_, _>>();
    for (index, (kind, target)) in links.iter().enumerate() {
        if *kind == 0 {
            continue;
        }
        let source = files.get(&path(target));
        match source.filter(|_| !SYMBOLIC.contains(kind)) {
            Some(source) => {
                items[index].size = items[*source].size;
                items[index].encrypted = items[*source].encrypted;
                same_as.insert(index, *source);
            }
            None => items[index].name.clear(),
        }
    }
    same_as
}
