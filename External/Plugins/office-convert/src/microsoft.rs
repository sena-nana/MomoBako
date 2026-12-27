//! 用 Microsoft Office 转换：关掉宏再打开文档，有时限，只收自己起的那个 Office。
//!
//! 文档可能是从网上收来的，打开它不能执行里面的宏。脚本先把 `AutomationSecurity` 设成 3（一律停用）并读回来核对，
//! 设不上就不打开。Office 由系统代为启动，不是脚本的子进程，脚本被停掉时它会留下，所以单独认出来再结束：
//! 起之前记下已有的同名进程，起之后多出来的、命令行写着由别的程序启动的那一个才是自己的；认不准就不动。
//!
//! 自己起的也可能被用户接着用：转换期间双击一个文档，系统会让它在这个进程里打开。所以退出前先关掉自己的文档，
//! 再看有没有别的文档、窗口是不是露出来了，有就留给用户；没退掉要强行结束时也先从外面看窗口，看不明白就不结束，
//! 只有对话框露着的不算有人在用，那是它自己在等人回答。

use std::sync::atomic::AtomicBool;
use std::time::Instant;

use office_convert_helper::{app_windows, app_windows::AppWindow, run};

use super::*;

/// 一次转换的时限。比 LibreOffice 的短一点，留出时间收掉卡住的 Office。
const OFFICE_LIMIT: Duration = Duration::from_secs(22);
/// 脚本没来得及认出自己起的 Office 时，再认一次的时限。
const FIND_LIMIT: Duration = Duration::from_secs(3);

/// 脚本结束以后，收掉没退的 Office 一共最多再用这么久。宿主只等 30 秒。
const AFTERWARDS: Duration = Duration::from_secs(6);
/// 留给用户的 Office 改回设置的时限。
const RESTORE_LIMIT: Duration = Duration::from_secs(3);
/// 让它退出以后，等它自己退掉的时间。
const QUIT_GRACE: Duration = Duration::from_secs(2);

/// 脚本写在 `error.txt` 里的这个词表示接上的是用户正开着的那个，没有拿来用。
const IN_USE: &str = "office-in-use";

/// 打开文档时给的密码，不会有文档真用它。Excel 的密码最长 15 个字符。
const NO_PASSWORD: &str = "momobako-none";

/// 没有转成的原因。
#[derive(Debug, PartialEq, Eq)]
pub(super) enum OfficeFailure {
    /// 用户正开着，不能借来用，可以换别的转换器。
    InUse,
    Failed(String),
}

impl OfficeFailure {
    /// 说给人听的原因。
    pub(super) fn explain(self, family: OfficeFamily) -> String {
        match self {
            Self::InUse => {
                let name = match family {
                    OfficeFamily::Word => "Word",
                    OfficeFamily::Spreadsheet => "Excel",
                    OfficeFamily::Presentation => "PowerPoint",
                };
                format!("{name} 正开着，为了不动你打开的文档，没有用它转换。关掉 {name} 再试。")
            }
            Self::Failed(error) => error,
        }
    }
}

impl From<String> for OfficeFailure {
    fn from(error: String) -> Self {
        Self::Failed(error)
    }
}

/// 一种 Office 程序：进程名、COM 名字和脚本里各不相同的几句。
struct OfficeProgram {
    process: &'static str,
    /// 文档窗口的类名，一个文档一个窗口。
    window_class: &'static str,
    /// 文档视图的窗口类名，从外面靠它连上指定的那个进程。
    view_class: &'static str,
    /// 只有一个实例：用户开着时再启动，拿到的就是用户那个。
    single: bool,
    prog_id: &'static str,
    /// 打开的文档在哪个集合里，用来看是不是接上了用户正开着的那个。
    documents: &'static str,
    /// 连受保护视图里的一共开着几个。
    opened: &'static str,
    /// 设置改之前的样子记下来，留给用户时用 `restore` 改回去。
    remember: &'static str,
    /// 从 `settings.txt` 读回 `remember` 记下的。
    recall: &'static str,
    prepare: &'static str,
    restore: &'static str,
    /// 把窗口露出来。
    show: &'static str,
    open: &'static str,
    export: &'static str,
    close: &'static str,
}

fn office_program(family: OfficeFamily) -> OfficeProgram {
    match family {
        OfficeFamily::Word => OfficeProgram {
            process: "WINWORD",
            window_class: "OpusApp",
            view_class: "_WwG",
            single: false,
            prog_id: "Word.Application",
            documents: "Documents",
            opened: "$app.Documents.Count + $app.ProtectedViewWindows.Count",
            remember: "$alerts = $app.DisplayAlerts",
            recall: "$alerts = [int]$settings[1]",
            prepare: "$app.Visible = $false; $app.DisplayAlerts = 0",
            restore: "$app.DisplayAlerts = $alerts",
            show: "$app.Visible = $true",
            // 有密码的立刻报错，不弹框；没有密码的不看这个参数。中间那个是不记进最近打开的文档。
            open: "$app.Documents.Open($source, $false, $true, $false, '{no_password}')",
            export: "$doc.ExportAsFixedFormat($target, 17)",
            close: "$doc.Close($false) | Out-Null",
        },
        OfficeFamily::Spreadsheet => OfficeProgram {
            process: "EXCEL",
            window_class: "XLMAIN",
            view_class: "EXCEL7",
            single: false,
            prog_id: "Excel.Application",
            documents: "Workbooks",
            opened: "$app.Workbooks.Count + $app.ProtectedViewWindows.Count",
            remember: "$alerts = $app.DisplayAlerts; $events = $app.EnableEvents",
            recall: "$alerts = [bool][int]$settings[1]; $events = [bool][int]$settings[2]",
            prepare:
                "$app.Visible = $false; $app.DisplayAlerts = $false; $app.EnableEvents = $false",
            restore: "$app.DisplayAlerts = $alerts; $app.EnableEvents = $events",
            show: "$app.Visible = $true",
            // 同上。中间那个只管文本文件的分隔符，照默认。
            open: "$app.Workbooks.Open($source, 0, $true, [Type]::Missing, '{no_password}')",
            export: "$doc.ExportAsFixedFormat(0, $target)",
            close: "$doc.Close($false) | Out-Null",
        },
        OfficeFamily::Presentation => OfficeProgram {
            process: "POWERPNT",
            window_class: "PPTFrameClass",
            view_class: "paneClassDC",
            single: true,
            prog_id: "PowerPoint.Application",
            documents: "Presentations",
            opened: "$app.Presentations.Count",
            remember: "$alerts = $app.DisplayAlerts",
            recall: "$alerts = [int]$settings[1]",
            // PowerPoint 的窗口不能设成隐藏，改为打开时不带窗口。
            prepare: "$app.DisplayAlerts = 1",
            restore: "$app.DisplayAlerts = $alerts",
            show: "$app.Visible = -1",
            // PowerPoint 打开时不能给密码，有密码的靠打开前认出来。
            open: "$app.Presentations.Open($source, -1, 0, 0)",
            export: "$doc.SaveAs($target, 32)",
            close: "$doc.Close()",
        },
    }
}

/// 认出自己起的 Office：不在 `before.txt` 里、命令行写着由别的程序启动，而且只有一个。进程号写进 `pid.txt`。
const FIND_OWN: &str = r#"
function Find-Own {
  $before = @([IO.File]::ReadAllLines("$state\before.txt"))
  $mine = @(Get-CimInstance Win32_Process -Filter "Name='{process}.EXE'" |
    Where-Object { ($before -notcontains "$($_.ProcessId)") -and ($_.CommandLine -match 'Embedding') })
  if ($mine.Count -ne 1) { return $false }
  [IO.File]::WriteAllText("$state\pid.txt", "$($mine[0].ProcessId)")
  return $true
}
"#;

/// 转换脚本。参数：源文件、PDF、记状态的目录。
///
/// 接上的是用户那个就什么都不动，写下 [`IN_USE`]。自己起的那个用完要退出，除非用户已经在里面开了文档或者窗口露了
/// 出来：那就改回设置、露出窗口、留给用户，并写下 `kept.txt`，外面看到它不会再去结束进程。退出前查不清的什么都
/// 不做，由外面看窗口决定。
const CONVERT: &str = r#"
$app = $null
$doc = $null
$shared = $true
$changed = $false
$code = 0
try {
  $running = @(Get-Process -Name '{process}' -ErrorAction SilentlyContinue | ForEach-Object { "$($_.Id)" })
  [IO.File]::WriteAllLines("$state\before.txt", [string[]]$running)
  if ({single} -and $running.Count -gt 0) { throw '{in_use}' }
  $app = New-Object -ComObject {prog_id}
  $shared = [bool]$app.Visible -or ($app.{documents}.Count -gt 0)
  if ($shared) { throw '{in_use}' }
  try { Find-Own | Out-Null } catch { }
  $security = [int]$app.AutomationSecurity
  {remember}
  [IO.File]::WriteAllLines("$state\settings.txt", [string[]]@($security, [int]$alerts, [int][bool]$events))
  $changed = $true
  $app.AutomationSecurity = 3
  if ([int]$app.AutomationSecurity -ne 3) { throw 'AutomationSecurity could not be set; the document was not opened.' }
  {prepare}
  $doc = {open}
  {export}
} catch {
  $code = 1
  [IO.File]::WriteAllText("$state\error.txt", "$($_.Exception.Message)")
} finally {
  if ($app -ne $null -and -not $shared) {
    $own = 0
    try { if ($doc -ne $null) { {close} } } catch { $own = 1 }
    $keep = $null
    try { $keep = [bool]$app.Visible -or (({opened}) -gt $own) } catch { }
    if ($keep) {
      try { [IO.File]::WriteAllText("$state\kept.txt", '') } catch { }
      if ($changed) {
        try { $app.AutomationSecurity = $security } catch { }
        try { {restore} } catch { }
      }
      try { {show} } catch { }
    } elseif ($keep -eq $false) {
      try { $app.Quit() } catch { }
    }
  }
}
exit $code
"#;

/// 脚本被停掉、没来得及改回设置，而那个 Office 要留给用户时补跑。
///
/// 用户可能同时开着好几个，按名字连上的不一定是要找的，所以从 `pid.txt` 里那个进程的文档窗口去连。
const RESTORE: &str = r#"
$settings = @([IO.File]::ReadAllLines("$state\settings.txt"))
$owner = [uint32]([IO.File]::ReadAllText("$state\pid.txt").Trim())
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class OwnOffice {
  delegate bool Each(IntPtr window, IntPtr extra);
  [DllImport("user32.dll")] static extern bool EnumWindows(Each each, IntPtr extra);
  [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr parent, Each each, IntPtr extra);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr window, StringBuilder name, int size);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window, out uint owner);
  [DllImport("oleacc.dll")] static extern int AccessibleObjectFromWindow(IntPtr window, uint id, ref Guid kind, [MarshalAs(UnmanagedType.IDispatch)] out object found);
  public static object View(uint process, string view) {
    object result = null;
    Each child = (window, extra) => {
      StringBuilder name = new StringBuilder(256);
      GetClassNameW(window, name, name.Capacity);
      if (name.ToString() != view) return true;
      Guid kind = new Guid("00020400-0000-0000-C000-000000000046");
      object found;
      if (AccessibleObjectFromWindow(window, 0xFFFFFFF0, ref kind, out found) == 0) result = found;
      return result == null;
    };
    EnumWindows((window, extra) => {
      uint owner;
      GetWindowThreadProcessId(window, out owner);
      if (owner == process) EnumChildWindows(window, child, IntPtr.Zero);
      return result == null;
    }, IntPtr.Zero);
    return result;
  }
}
'@
$view = [OwnOffice]::View($owner, '{view_class}')
if ($view -eq $null) { throw 'No document window to reach it through.' }
$app = $view.Application
{recall}
$app.AutomationSecurity = [int]$settings[0]
{restore}
"#;

const PREAMBLE: &str = r#"
$ErrorActionPreference = 'Stop'
$source = $args[0]
$target = $args[1]
$state = $args[2]
"#;

fn convert_script(family: OfficeFamily) -> String {
    let program = office_program(family);
    [PREAMBLE, FIND_OWN, CONVERT]
        .concat()
        .replace("{process}", program.process)
        .replace("{prog_id}", program.prog_id)
        .replace("{single}", if program.single { "$true" } else { "$false" })
        .replace("{in_use}", IN_USE)
        .replace("{documents}", program.documents)
        .replace("{opened}", program.opened)
        .replace("{remember}", program.remember)
        .replace("{prepare}", program.prepare)
        .replace("{restore}", program.restore)
        .replace("{show}", program.show)
        .replace("{open}", program.open)
        .replace("{no_password}", NO_PASSWORD)
        .replace("{export}", program.export)
        .replace("{close}", program.close)
}

fn find_script(family: OfficeFamily) -> String {
    [PREAMBLE, FIND_OWN, "Find-Own | Out-Null\n"]
        .concat()
        .replace("{process}", office_program(family).process)
}

fn restore_script(family: OfficeFamily) -> String {
    let program = office_program(family);
    [PREAMBLE, RESTORE]
        .concat()
        .replace("{view_class}", program.view_class)
        .replace("{recall}", program.recall)
        .replace("{restore}", program.restore)
}

/// 是不是对话框：系统的、新版 Office 自己画的，和 Word、Excel 老式的（`bosa_sdm_` 后面跟着各自的名字）。
fn is_dialog(class: &str) -> bool {
    matches!(class, "#32770" | "NUIDialog") || class.starts_with("bosa_sdm_")
}

/// 能不能强行结束这个 Office：露出来的最多是对话框，文档窗口也最多是自己打开的那一个。
///
/// 自己开的文档都不带窗口，用户打开的一定看得到。只露着对话框的是它自己在问话，没有人会答，留着只会越积越多。
fn may_stop(windows: &[AppWindow], class: &str) -> Result<(), &'static str> {
    let mut shown = windows.iter().filter(|window| window.visible);
    if shown.any(|window| !is_dialog(&window.class)) {
        return Err("它的窗口露出来了，用户可能正在用");
    }
    let documents = windows.iter().filter(|window| window.class == class);
    if documents.count() > 1 {
        return Err("里面还开着别的文档");
    }
    Ok(())
}

pub(super) fn convert_with_microsoft_office(
    runtime: &RuntimeContext,
    converter: &SelectedConverter,
    source_path: &Path,
    pdf_path: &Path,
) -> Result<(), OfficeFailure> {
    if !cfg!(windows) {
        return Err("Microsoft Office 转换仅支持 Windows。".to_string().into());
    }
    // 每次用新的目录：留着没结束的 Office 可能还占着上一次的文件，里面的进程号也不能拿来当这一次的。
    let work_dir = office_temp_dir(runtime).join(format!(
        "office-{}-{}",
        std::process::id(),
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    clear_old_work_dirs(runtime);
    fs::create_dir_all(&work_dir).map_err(io_error)?;
    let result = OfficeRun {
        runtime,
        shell: Path::new("powershell.exe"),
        family: converter.family,
        work_dir: &work_dir,
        limit: OFFICE_LIMIT,
        windows: app_windows::of_process,
    }
    .convert(source_path)
    .and_then(|generated| Ok(place_pdf(&generated, pdf_path)?));
    remove_dir_all_with_warning(
        runtime,
        &work_dir,
        "conversionTempCleanupFailed",
        "Office 转换临时目录清理失败。",
    );
    result.map_err(|failure| match failure {
        OfficeFailure::Failed(error) => {
            OfficeFailure::Failed(format!("Microsoft Office 转换失败：{error}"))
        }
        in_use => in_use,
    })
}

/// 清掉以前没删成的目录。新的可能还有别的转换在用，不动。
fn clear_old_work_dirs(runtime: &RuntimeContext) {
    const OLD: Duration = Duration::from_secs(60 * 60);
    let Ok(entries) = fs::read_dir(office_temp_dir(runtime)) else {
        // 头一次用时还没有这个目录。
        return;
    };
    for entry in entries.flatten() {
        let ours = entry.file_name().to_string_lossy().starts_with("office-");
        let old = entry
            .metadata()
            .and_then(|found| found.modified())
            .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > OLD));
        if ours && old {
            remove_dir_all_with_warning(
                runtime,
                &entry.path(),
                "conversionTempCleanupFailed",
                "Office 转换临时目录清理失败。",
            );
        }
    }
}

/// 跑一次转换脚本。
struct OfficeRun<'a> {
    runtime: &'a RuntimeContext,
    shell: &'a Path,
    family: OfficeFamily,
    /// 脚本、状态和 PDF 都放在这里，用完整个删掉。
    work_dir: &'a Path,
    limit: Duration,
    /// 看一个进程有哪些窗口。
    windows: fn(u32) -> std::io::Result<Vec<AppWindow>>,
}

impl OfficeRun<'_> {
    /// 返回写好的 PDF。成没成都把自己起的 Office 收掉。
    fn convert(&self, source: &Path) -> Result<PathBuf, OfficeFailure> {
        let target = self.work_dir.join("result.pdf");
        let done = self.script(
            "convert.ps1",
            &convert_script(self.family),
            source,
            &target,
            self.limit,
            "转换脚本",
        );
        if done.is_ok() && target.is_file() {
            self.clean_up(source, &target, QUIT_GRACE);
            return Ok(target);
        }
        let written = fs::read_to_string(self.work_dir.join("error.txt")).ok();
        // 脚本自己走完了的已经让 Office 退出，等一等；中途停掉的不用等。
        let grace = written.as_ref().map_or(Duration::ZERO, |_| QUIT_GRACE);
        let reason = written
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
            .or(done.err())
            .unwrap_or_else(|| "没有生成 PDF".to_string());
        if reason == IN_USE {
            return Err(OfficeFailure::InUse);
        }
        self.clean_up(source, &target, grace);
        Err(reason.into())
    }

    fn script(
        &self,
        name: &str,
        text: &str,
        source: &Path,
        target: &Path,
        limit: Duration,
        what: &str,
    ) -> Result<(), String> {
        let path = self.work_dir.join(name);
        fs::write(&path, text).map_err(io_error)?;
        run::run_limited(
            Command::new(self.shell)
                .args(["-NoProfile", "-NonInteractive"])
                .args(["-ExecutionPolicy", "Bypass", "-File"])
                .arg(&path)
                .arg(source)
                .arg(target)
                .arg(self.work_dir),
            limit,
            &AtomicBool::new(false),
            what,
        )
    }

    /// 收掉自己起的那个 Office，没收掉的记下来。
    fn clean_up(&self, source: &Path, target: &Path, grace: Duration) {
        if let Some(left) = self.stop_own_office(source, target, grace) {
            write_runtime_warning(
                self.runtime,
                "officeProcessNotStopped",
                "转换用的 Office 没有收掉，可能还留在后台。",
                left,
            );
        }
    }

    /// 收掉自己起的那个 Office，没收掉时返回原因。用户在用的不动，只把改过的设置改回去。先等 `grace` 让它自己退掉。
    ///
    /// 脚本卡在启动 Office 那一步时还没来得及认，这里补认一次。
    fn stop_own_office(
        &self,
        source: &Path,
        target: &Path,
        grace: Duration,
    ) -> Option<serde_json::Value> {
        if self.work_dir.join("kept.txt").is_file() {
            return None;
        }
        let ends = Instant::now() + AFTERWARDS;
        let left = |most: Duration| ends.saturating_duration_since(Instant::now()).min(most);
        let pid_path = self.work_dir.join("pid.txt");
        let mut problem = None;
        if !pid_path.is_file() && self.work_dir.join("before.txt").is_file() {
            problem = self
                .script(
                    "find.ps1",
                    &find_script(self.family),
                    source,
                    target,
                    left(FIND_LIMIT),
                    "查找 Office 进程",
                )
                .err();
        }
        let program = office_program(self.family);
        let name = format!("{}.exe", program.process.to_lowercase());
        let pid = fs::read_to_string(&pid_path)
            .ok()
            .and_then(|raw| raw.trim().parse::<u32>().ok());
        // 正常退出的已经不在；进程号换了主人的名字对不上。
        let still_there = |pid: &u32| {
            process_command(*pid).is_some_and(|command| command.to_lowercase().contains(&name))
        };
        let quits = Instant::now() + left(grace);
        let mut ours = pid.filter(still_there);
        while ours.is_some() && Instant::now() < quits {
            thread::sleep(Duration::from_millis(100));
            ours = ours.filter(still_there);
        }
        let mut restored = None;
        if let Some(pid) = ours {
            problem = match (self.windows)(pid) {
                Err(error) => Some(format!("看不到它的窗口：{error}")),
                Ok(windows) => match may_stop(&windows, program.window_class) {
                    Ok(()) => stop_process(pid).err(),
                    Err(in_use) => {
                        let limit = left(RESTORE_LIMIT);
                        let done = self.restore_settings(source, target, limit);
                        restored = Some(done.unwrap_or_else(|error| error));
                        Some(in_use.to_string())
                    }
                },
            };
        }
        problem.map(|error| {
            serde_json::json!({ "process": name, "pid": ours, "error": error, "settings": restored })
        })
    }

    /// 把留给用户的那个 Office 的设置改回转换以前的样子，说出结果。
    fn restore_settings(
        &self,
        source: &Path,
        target: &Path,
        limit: Duration,
    ) -> Result<String, String> {
        if !self.work_dir.join("settings.txt").is_file() {
            return Ok("还没有改过".to_string());
        }
        self.script(
            "restore.ps1",
            &restore_script(self.family),
            source,
            target,
            limit,
            "改回 Office 设置",
        )
        .map(|()| "已经改回去".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FAMILIES: [OfficeFamily; 3] = [
        OfficeFamily::Word,
        OfficeFamily::Spreadsheet,
        OfficeFamily::Presentation,
    ];

    #[test]
    fn macros_are_off_and_checked_before_anything_is_opened() {
        for family in FAMILIES {
            let script = convert_script(family);
            let at = |text: &str| {
                script
                    .find(text)
                    .unwrap_or_else(|| panic!("{family:?} 的脚本里没有 {text}"))
            };
            let opened = at(".Open($source");
            assert!(at("$app.AutomationSecurity = 3") < at("-ne 3) { throw"));
            assert!(at("-ne 3) { throw") < opened);
            assert!(at("$ErrorActionPreference = 'Stop'") < opened);
            // 认出自己起的那个也在打开文档之前，卡在打开时才收得掉。
            assert!(at("try { Find-Own | Out-Null }") < opened);
            assert_eq!(script.matches(".Open(").count(), 1);
            for left in [
                "{process}",
                "{prog_id}",
                "{documents}",
                "{prepare}",
                "{open}",
                "{single}",
                "{in_use}",
                "{remember}",
                "{restore}",
                "{show}",
                "{opened}",
                "{no_password}",
                "{view_class}",
                "{recall}",
            ] {
                assert!(!script.contains(left), "{left}");
                assert!(!restore_script(family).contains(left), "{left}");
            }
            // 有密码的立刻报错。PowerPoint 打开时不能给密码。
            let gives_password = opened < script.find(", 'momobako-none')").unwrap_or_default();
            assert_eq!(gives_password, family != OfficeFamily::Presentation);
        }
    }

    /// 接上的是用户那个就不用；自己起的也要先关自己的文档、看清楚没有别人在用才退出。
    #[test]
    fn an_office_the_user_works_in_is_left_open() {
        for family in FAMILIES {
            let script = convert_script(family);
            let at = |text: &str| script.find(text).unwrap_or_else(|| panic!("{text}"));
            assert_eq!(script.matches(".Quit()").count(), 1);
            assert!(at("if ($shared) { throw 'office-in-use' }") < at("AutomationSecurity = 3"));
            assert!(at("$app -ne $null -and -not $shared") < at("$doc.Close("));
            assert!(at("$doc.Close(") < at("$keep = [bool]$app.Visible"));
            let protected = script.contains("$app.ProtectedViewWindows.Count) -gt $own");
            assert_eq!(protected, family != OfficeFamily::Presentation);
            // 改以前的样子先写下来，脚本被停掉也改得回去。
            assert!(at("settings.txt") < at("$app.AutomationSecurity = 3"));
            let restore = restore_script(family);
            for setting in ["AutomationSecurity = [int]", "DisplayAlerts = $alerts"] {
                assert!(restore.contains(setting), "{setting}");
            }
            let events = restore.contains("EnableEvents = $events");
            assert_eq!(events, family == OfficeFamily::Spreadsheet);
            assert!(at("elseif ($keep -eq $false)") < at("$app.Quit()"));
            assert!(at("if ($keep) {") < at("$app.AutomationSecurity = $security"));
            assert!(at("$app.AutomationSecurity = $security") < at("elseif"));
            assert!(at("$app.DisplayAlerts = $alerts") < at("elseif"));
            let single = family == OfficeFamily::Presentation;
            assert!(at(&format!("if (${single} -and $running.Count")) < at("New-Object"));
            assert!(find_script(family).contains(office_program(family).process));
        }
    }

    #[test]
    fn only_an_unseen_office_without_other_documents_may_be_stopped() {
        let window = |visible, class: &str| AppWindow {
            visible,
            class: class.to_string(),
        };
        let own = || window(false, "OpusApp");
        assert_eq!(may_stop(&[], "OpusApp"), Ok(()));
        assert_eq!(
            may_stop(&[own(), window(false, "MsoStdCompMgr")], "OpusApp"),
            Ok(())
        );
        assert!(may_stop(&[own(), own()], "OpusApp").is_err());
        assert!(may_stop(&[own(), window(true, "OpusApp")], "OpusApp").is_err());
        // 只露着对话框的是它自己在问，比如要密码。
        for dialog in ["#32770", "NUIDialog", "bosa_sdm_msword"] {
            let asking = window(true, dialog);
            assert_eq!(may_stop(&[own(), asking.clone()], "OpusApp"), Ok(()));
            assert!(may_stop(&[own(), own(), asking.clone()], "OpusApp").is_err());
            assert!(may_stop(&[window(true, "OpusApp"), asking], "OpusApp").is_err());
        }
        assert!(may_stop(&[own(), window(true, "MsoSplash")], "OpusApp").is_err());
    }

    #[cfg(unix)]
    mod with_a_stand_in {
        use super::*;
        use std::os::unix::fs::PermissionsExt;

        fn workspace(name: &str, shell: &str) -> (PathBuf, RuntimeContext) {
            let root =
                std::env::temp_dir().join(format!("office-ms-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(root.join("work")).unwrap();
            fs::write(root.join("shell"), format!("#!/bin/sh\n{shell}")).unwrap();
            fs::set_permissions(root.join("shell"), fs::Permissions::from_mode(0o755)).unwrap();
            let runtime = RuntimeContext {
                plugin_data_dir: root.join("data"),
                service_root_dir: root.join("service"),
                plugin_runtime_dir: PathBuf::new(),
                config: PluginConfig {
                    converter_mode: ConverterMode::Auto,
                    auto_download_libreoffice: false,
                },
            };
            (root, runtime)
        }

        fn convert(root: &Path, runtime: &RuntimeContext) -> Result<PathBuf, OfficeFailure> {
            convert_seeing(root, runtime, |_| Ok(Vec::new()))
        }

        fn convert_seeing(
            root: &Path,
            runtime: &RuntimeContext,
            windows: fn(u32) -> std::io::Result<Vec<AppWindow>>,
        ) -> Result<PathBuf, OfficeFailure> {
            with_run(root, runtime, windows, |run| {
                run.convert(Path::new("/repo/a.docx"))
            })
        }

        fn with_run<T>(
            root: &Path,
            runtime: &RuntimeContext,
            windows: fn(u32) -> std::io::Result<Vec<AppWindow>>,
            ask: impl FnOnce(&OfficeRun) -> T,
        ) -> T {
            ask(&OfficeRun {
                windows,
                runtime,
                shell: &root.join("shell"),
                family: OfficeFamily::Word,
                work_dir: &root.join("work"),
                limit: Duration::from_millis(700),
            })
        }

        /// 脚本跑完以后收拾一遍，返回要记进日志的。
        fn left_over(
            root: &Path,
            runtime: &RuntimeContext,
            windows: fn(u32) -> std::io::Result<Vec<AppWindow>>,
        ) -> Option<serde_json::Value> {
            with_run(root, runtime, windows, |run| {
                run.stop_own_office(Path::new("/repo/a.docx"), Path::new("/x"), QUIT_GRACE)
            })
        }

        fn document_shown(_pid: u32) -> std::io::Result<Vec<AppWindow>> {
            Ok(vec![AppWindow {
                visible: true,
                class: "OpusApp".into(),
            }])
        }

        /// 起一个假的 Office，返回它的进程号和收尸的线程。
        fn office(name: &str) -> (u32, thread::JoinHandle<()>) {
            let mut child = Command::new("sh")
                .args(["-c", "sleep 60; :", name])
                .spawn()
                .unwrap();
            let pid = child.id();
            (
                pid,
                thread::spawn(move || {
                    child.wait().unwrap();
                }),
            )
        }

        #[test]
        fn a_stuck_office_is_stopped_after_the_limit() {
            let (pid, reaper) = office("winword.exe");
            let (root, runtime) = workspace(
                "stuck",
                &format!(
                    "case \"$6\" in *convert.ps1) echo {pid} > \"$9/pid.txt\"; sleep 60;; esac"
                ),
            );
            let started = Instant::now();
            let error = convert(&root, &runtime).unwrap_err();
            assert!(
                matches!(&error, OfficeFailure::Failed(why) if why.contains("已经停掉")),
                "{error:?}"
            );
            assert!(started.elapsed() < Duration::from_secs(10));
            reaper.join().unwrap();
            fs::remove_dir_all(root).unwrap();
        }

        /// 卡在启动 Office 那一步：脚本没写下进程号，停掉以后补认。
        #[test]
        fn an_office_stuck_while_starting_is_found_afterwards() {
            let (pid, reaper) = office("winword.exe");
            let (root, runtime) = workspace(
                "starting",
                &format!(
                    "case \"$6\" in\n*convert.ps1) echo > \"$9/before.txt\"; sleep 60;;\n\
                     *find.ps1) echo {pid} > \"$9/pid.txt\";;\nesac"
                ),
            );
            convert(&root, &runtime).unwrap_err();
            reaper.join().unwrap();
            fs::remove_dir_all(root).unwrap();
        }

        /// 进程号上已经是别的程序，不动它；失败的原因来自脚本。
        #[test]
        fn a_process_with_another_name_is_not_touched() {
            let (pid, reaper) = office("notes");
            let (root, runtime) = workspace(
                "other",
                &format!("echo {pid} > \"$9/pid.txt\"; echo blocked > \"$9/error.txt\"; exit 1"),
            );
            assert_eq!(
                convert(&root, &runtime).unwrap_err(),
                OfficeFailure::Failed("blocked".into())
            );
            assert!(process_command(pid).is_some());
            stop_process(pid).unwrap();
            reaper.join().unwrap();
            fs::remove_dir_all(root).unwrap();
        }

        /// 用户在里面开了文档、看不清窗口、脚本已经留给用户的，都不结束。
        #[test]
        fn an_office_that_may_be_in_use_is_not_stopped() {
            let (pid, reaper) = office("winword.exe");
            let seen: [fn(u32) -> std::io::Result<Vec<AppWindow>>; 3] = [
                document_shown,
                |_| Err(std::io::Error::other("no desktop")),
                |_| Ok(Vec::new()),
            ];
            for (index, windows) in seen.into_iter().enumerate() {
                let kept = if index == 2 {
                    "echo > \"$9/kept.txt\";"
                } else {
                    ""
                };
                let (root, runtime) = workspace(
                    &format!("in-use-{index}"),
                    &format!("echo {pid} > \"$9/pid.txt\"; {kept} exit 1"),
                );
                convert_seeing(&root, &runtime, windows).unwrap_err();
                assert!(process_command(pid).is_some(), "{index}");
                fs::remove_dir_all(root).unwrap();
            }
            stop_process(pid).unwrap();
            reaper.join().unwrap();
        }

        /// 脚本停掉以后才看出用户在用：不结束，补跑一次改回设置，再说清楚有没有改成。
        #[test]
        fn the_settings_of_an_office_left_to_the_user_are_put_back() {
            let (pid, reaper) = office("winword.exe");
            for (index, (ending, wanted)) in [
                ("exit 0", "已经改回去"),
                ("exit 1", "没有成功"),
                ("sleep 60", "已经停掉"),
            ]
            .into_iter()
            .enumerate()
            {
                let (root, runtime) = workspace(
                    &format!("restore-{index}"),
                    &format!("case \"$6\" in *restore.ps1) {ending};; esac; exit 9"),
                );
                let started = Instant::now();
                fs::write(root.join("work/pid.txt"), pid.to_string()).unwrap();
                let left = left_over(&root, &runtime, document_shown).unwrap();
                assert_eq!(left["settings"], "还没有改过");
                fs::write(root.join("work/settings.txt"), "1\n1\n1").unwrap();
                let left = left_over(&root, &runtime, document_shown).unwrap();
                let settings = left["settings"].as_str().unwrap();
                assert!(settings.contains(wanted), "{settings}");
                assert!(started.elapsed() < AFTERWARDS * 2);
                assert!(process_command(pid).is_some());
                fs::remove_dir_all(root).unwrap();
            }
            stop_process(pid).unwrap();
            reaper.join().unwrap();
        }

        /// 转成了但 Office 没退掉：用户在用就留着，没人用就结束，自己正在退的等它退完。
        #[test]
        fn an_office_left_after_a_finished_conversion_is_handled_too() {
            let done = |pid: u32| format!("echo {pid} > \"$9/pid.txt\"; echo pdf > \"$8\"");
            let (pid, reaper) = office("winword.exe");
            let (root, runtime) = workspace("done-in-use", &done(pid));
            convert_seeing(&root, &runtime, document_shown).unwrap();
            assert!(process_command(pid).is_some());
            assert!(left_over(&root, &runtime, document_shown).is_some());
            fs::remove_dir_all(root).unwrap();

            let (root, runtime) = workspace("done-left", &done(pid));
            convert(&root, &runtime).unwrap();
            reaper.join().unwrap();
            fs::remove_dir_all(root).unwrap();

            let (pid, reaper) = office("winword.exe");
            let (root, runtime) = workspace("done-quitting", &done(pid));
            let quits = thread::spawn(move || {
                thread::sleep(Duration::from_millis(600));
                stop_process(pid).unwrap();
            });
            convert_seeing(&root, &runtime, |_| panic!("it has quit by itself")).unwrap();
            quits.join().unwrap();
            reaper.join().unwrap();
            fs::remove_dir_all(root).unwrap();
        }

        #[test]
        fn an_office_the_user_has_open_is_reported_as_in_use() {
            let (root, runtime) = workspace(
                "open",
                &format!("printf {IN_USE} > \"$9/error.txt\"; exit 1"),
            );
            assert_eq!(convert(&root, &runtime).unwrap_err(), OfficeFailure::InUse);
            fs::remove_dir_all(root).unwrap();
        }

        #[test]
        fn a_finished_conversion_returns_its_pdf() {
            let (root, runtime) = workspace("done", "echo pdf > \"$8\"");
            assert_eq!(
                convert(&root, &runtime).unwrap(),
                root.join("work/result.pdf")
            );
            fs::remove_dir_all(root).unwrap();
        }
    }
}
