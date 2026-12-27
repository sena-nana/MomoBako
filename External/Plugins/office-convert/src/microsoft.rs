//! 用 Microsoft Office 转换：关掉宏再打开文档，有时限，只收自己起的那个 Office。
//!
//! 文档可能是从网上收来的，打开它不能执行里面的宏。脚本先把 `AutomationSecurity` 设成 3（一律停用）并读回来核对，
//! 设不上就不打开。Office 由系统代为启动，不是脚本的子进程，脚本被停掉时它会留下，所以单独认出来再结束：
//! 起之前记下已有的同名进程，起之后多出来的、命令行写着由别的程序启动的那一个才是自己的；认不准就不动。

use std::sync::atomic::AtomicBool;

use office_convert_helper::run;

use super::*;

/// 一次转换的时限。比 LibreOffice 的短一点，留出时间收掉卡住的 Office。
const OFFICE_LIMIT: Duration = Duration::from_secs(22);
/// 脚本没来得及认出自己起的 Office 时，再认一次的时限。
const FIND_LIMIT: Duration = Duration::from_secs(3);

/// 一种 Office 程序：进程名、COM 名字和脚本里各不相同的几句。
struct OfficeProgram {
    process: &'static str,
    prog_id: &'static str,
    /// 打开的文档在哪个集合里，用来看是不是接上了用户正开着的那个。
    documents: &'static str,
    /// 只在自己起的那个里设置。
    prepare: &'static str,
    open: &'static str,
    export: &'static str,
    close: &'static str,
}

fn office_program(family: OfficeFamily) -> OfficeProgram {
    match family {
        OfficeFamily::Word => OfficeProgram {
            process: "WINWORD",
            prog_id: "Word.Application",
            documents: "Documents",
            prepare: "$app.Visible = $false; $app.DisplayAlerts = 0",
            open: "$app.Documents.Open($source, $false, $true)",
            export: "$doc.ExportAsFixedFormat($target, 17)",
            close: "$doc.Close($false) | Out-Null",
        },
        OfficeFamily::Spreadsheet => OfficeProgram {
            process: "EXCEL",
            prog_id: "Excel.Application",
            documents: "Workbooks",
            prepare:
                "$app.Visible = $false; $app.DisplayAlerts = $false; $app.EnableEvents = $false",
            open: "$app.Workbooks.Open($source, 0, $true)",
            export: "$doc.ExportAsFixedFormat(0, $target)",
            close: "$doc.Close($false) | Out-Null",
        },
        OfficeFamily::Presentation => OfficeProgram {
            process: "POWERPNT",
            prog_id: "PowerPoint.Application",
            documents: "Presentations",
            // PowerPoint 的窗口不能设成隐藏，改为打开时不带窗口。
            prepare: "$app.DisplayAlerts = 1",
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
/// PowerPoint 只有一个实例，用户正开着时接上的就是用户那个：不改它的界面、不退出它，宏的设置用完改回去。
const CONVERT: &str = r#"
$app = $null
$doc = $null
$shared = $true
$security = $null
$code = 0
try {
  $running = @(Get-Process -Name '{process}' -ErrorAction SilentlyContinue | ForEach-Object { "$($_.Id)" })
  [IO.File]::WriteAllLines("$state\before.txt", [string[]]$running)
  $app = New-Object -ComObject {prog_id}
  $shared = [bool]$app.Visible -or ($app.{documents}.Count -gt 0)
  if (-not $shared) { try { Find-Own | Out-Null } catch { } }
  $security = [int]$app.AutomationSecurity
  $app.AutomationSecurity = 3
  if ([int]$app.AutomationSecurity -ne 3) { throw 'AutomationSecurity could not be set; the document was not opened.' }
  if (-not $shared) { {prepare} }
  $doc = {open}
  {export}
} catch {
  $code = 1
  [IO.File]::WriteAllText("$state\error.txt", "$($_.Exception.Message)")
} finally {
  try { if ($doc -ne $null) { {close} } } catch { }
  try { if ($shared -and $security -ne $null) { $app.AutomationSecurity = $security } } catch { }
  try { if (-not $shared -and $app -ne $null) { $app.Quit() } } catch { }
}
exit $code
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
        .replace("{documents}", program.documents)
        .replace("{prepare}", program.prepare)
        .replace("{open}", program.open)
        .replace("{export}", program.export)
        .replace("{close}", program.close)
}

fn find_script(family: OfficeFamily) -> String {
    [PREAMBLE, FIND_OWN, "Find-Own | Out-Null\n"]
        .concat()
        .replace("{process}", office_program(family).process)
}

pub(super) fn convert_with_microsoft_office(
    runtime: &RuntimeContext,
    converter: &SelectedConverter,
    source_path: &Path,
    pdf_path: &Path,
) -> Result<(), String> {
    if !cfg!(windows) {
        return Err("Microsoft Office 转换仅支持 Windows。".to_string());
    }
    let work_dir = office_temp_dir(runtime).join(format!(
        "office-{}",
        preview_cache_temp_key(source_path, pdf_path)
    ));
    let clean = || {
        remove_dir_all_with_warning(
            runtime,
            &work_dir,
            "conversionTempCleanupFailed",
            "Office 转换临时目录清理失败。",
        );
    };
    clean();
    fs::create_dir_all(&work_dir).map_err(io_error)?;
    let result = OfficeRun {
        runtime,
        shell: Path::new("powershell.exe"),
        family: converter.family,
        work_dir: &work_dir,
        limit: OFFICE_LIMIT,
    }
    .convert(source_path)
    .and_then(|generated| place_pdf(&generated, pdf_path));
    clean();
    result.map_err(|error| format!("Microsoft Office 转换失败：{error}"))
}

/// 跑一次转换脚本。
struct OfficeRun<'a> {
    runtime: &'a RuntimeContext,
    shell: &'a Path,
    family: OfficeFamily,
    /// 脚本、状态和 PDF 都放在这里，用完整个删掉。
    work_dir: &'a Path,
    limit: Duration,
}

impl OfficeRun<'_> {
    /// 返回写好的 PDF。没有成功时把自己起的 Office 收掉。
    fn convert(&self, source: &Path) -> Result<PathBuf, String> {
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
            return Ok(target);
        }
        let reason = fs::read_to_string(self.work_dir.join("error.txt"))
            .ok()
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty())
            .or(done.err())
            .unwrap_or_else(|| "没有生成 PDF".to_string());
        self.stop_own_office(source, &target);
        Err(reason)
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

    /// 收掉自己起的那个 Office。脚本卡在启动 Office 那一步时还没来得及认，这里补认一次。
    fn stop_own_office(&self, source: &Path, target: &Path) {
        let pid_path = self.work_dir.join("pid.txt");
        let mut problem = None;
        if !pid_path.is_file() && self.work_dir.join("before.txt").is_file() {
            problem = self
                .script(
                    "find.ps1",
                    &find_script(self.family),
                    source,
                    target,
                    FIND_LIMIT,
                    "查找 Office 进程",
                )
                .err();
        }
        let pid = fs::read_to_string(&pid_path)
            .ok()
            .and_then(|raw| raw.trim().parse::<u32>().ok());
        let name = format!("{}.exe", office_program(self.family).process.to_lowercase());
        // 正常退出的已经不在；进程号换了主人的名字对不上。
        let ours = pid.filter(|pid| {
            process_command(*pid).is_some_and(|command| command.to_lowercase().contains(&name))
        });
        if let Some(pid) = ours {
            problem = stop_process(pid).err();
        }
        if let Some(error) = problem {
            write_runtime_warning(
                self.runtime,
                "officeProcessNotStopped",
                "转换用的 Office 没有收掉，可能还留在后台。",
                serde_json::json!({ "process": name, "pid": ours, "error": error }),
            );
        }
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
            ] {
                assert!(!script.contains(left), "{left}");
            }
        }
    }

    /// 用户开着的不退出：退出前必须先确认不是接上了用户那个。
    #[test]
    fn an_office_the_user_has_open_is_left_alone() {
        for family in FAMILIES {
            let script = convert_script(family);
            assert_eq!(script.matches(".Quit()").count(), 1);
            assert!(script.contains("if (-not $shared -and $app -ne $null) { $app.Quit() }"));
            assert!(script.contains("$shared = $true\n"));
            assert!(find_script(family).contains(office_program(family).process));
        }
    }

    #[cfg(unix)]
    mod with_a_stand_in {
        use super::*;
        use std::os::unix::fs::PermissionsExt;
        use std::time::Instant;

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

        fn convert(root: &Path, runtime: &RuntimeContext) -> Result<PathBuf, String> {
            OfficeRun {
                runtime,
                shell: &root.join("shell"),
                family: OfficeFamily::Word,
                work_dir: &root.join("work"),
                limit: Duration::from_millis(700),
            }
            .convert(Path::new("/repo/a.docx"))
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
            assert!(error.contains("已经停掉"), "{error}");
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
            assert_eq!(convert(&root, &runtime).unwrap_err(), "blocked");
            assert!(process_command(pid).is_some());
            stop_process(pid).unwrap();
            reaper.join().unwrap();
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
