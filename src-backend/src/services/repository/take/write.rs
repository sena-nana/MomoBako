//! 一件一件写出去：起名、转格式、下载在线的，记下写到哪了。

use super::*;

/// 转格式失败时剩得比这还少，就当是盘满了。
const NEARLY_FULL: u64 = 4 * 1024 * 1024;

/// 已经写到哪了。
#[derive(Default)]
pub(super) struct Tally {
    phase: &'static str,
    done: std::cell::Cell<usize>,
    pub(super) total: std::cell::Cell<usize>,
    bytes: std::cell::Cell<u64>,
    current: std::cell::RefCell<String>,
}

impl Tally {
    pub(super) fn new(phase: &'static str) -> Self {
        Self {
            phase,
            ..Self::default()
        }
    }

    fn step(&self, files: usize) {
        self.done.set(self.done.get() + files);
    }
}

/// 选中的一项，编号数的就是它。
pub(super) enum Unit {
    Here(Batch),
    /// 轮到它才下载。
    Fetch(Fetch),
}

/// 一处东西和它里面的文件。
pub(super) struct Batch {
    pub(super) place: Place,
    pub(super) pieces: Vec<Piece>,
}

impl Batch {
    pub(super) fn bytes(&self) -> u64 {
        self.bytes_of(|_| true)
    }

    pub(super) fn bytes_of(&self, counted: impl Fn(&Piece) -> bool) -> u64 {
        let pieces = self.pieces.iter().filter(|piece| counted(piece));
        pieces.map(|piece| piece.bytes).sum()
    }
}

/// 往外写时照着做的几件事。
pub(super) struct Export<'a> {
    pub(super) finder: &'a Finder<'a>,
    pub(super) converter: Option<&'a Converter>,
    naming: TakeNaming,
    metadata: bool,
    /// 写进暂存、备给别人读：能直接交原来位置的不复制，下载的留着，一共不能超过上限。
    pub(super) handing: bool,
}

impl<'a> Export<'a> {
    pub(super) fn new(
        finder: &'a Finder<'a>,
        converter: Option<&'a Converter>,
        naming: TakeNaming,
        metadata: bool,
    ) -> Self {
        Self {
            finder,
            converter,
            naming,
            metadata,
            handing: false,
        }
    }

    fn name(&self, mut name: Name, number: &str) -> Name {
        name.stem = match self.naming {
            TakeNaming::Original => return name,
            TakeNaming::Numbered => number.to_string(),
            TakeNaming::NumberedOriginal => format!("{number} {}", name.stem),
        };
        name
    }

    /// 停下来的原因，照写到哪儿说：备给别人的整份作废，文件夹里写好的留着，压缩包整个删掉。
    fn stopped(&self, halt: Halt, output: &Output) -> String {
        match halt {
            Halt::Full if self.handing => "磁盘写满了，没有备好。".to_string(),
            Halt::Full => output.disk_full(),
            halt => halt.reason(),
        }
    }
}

struct WrittenFile {
    /// 在输出里的路径；直接交原来位置的没有。
    inside: Option<String>,
    taken: TakenFile,
}

/// 写到现在的结果。
struct Written<'a> {
    output: Output,
    files: Vec<TakenFile>,
    failed: &'a mut Vec<TakeFailure>,
    /// 在资源库里的路径和写好以后在输出里的路径，写信息用。
    placed: Vec<(String, String)>,
}

impl Take<'_> {
    pub(super) fn show(&self, tally: &Tally, current: &str) {
        let name = current.trim_end_matches('/').rsplit('/').next();
        *tally.current.borrow_mut() = name.unwrap_or(current).to_string();
        self.tell(tally);
    }

    fn tell(&self, tally: &Tally) {
        let (done, total) = (tally.done.get(), tally.total.get());
        (self.report)(TakeProgress {
            phase: tally.phase.to_string(),
            label: tally.current.borrow().clone(),
            current: done,
            total,
            percent: (total > 1).then(|| done as f32 / total as f32 * 100.0),
        });
    }

    /// 一项一项写。`ready` 是不用写、已经能交出去的个数，一个也没写成时靠它分清是不是全都失败。
    pub(super) fn write_units(
        &self,
        units: Vec<Unit>,
        plan: Export<'_>,
        output: Output,
        failed: &mut Vec<TakeFailure>,
        tally: &Tally,
        ready: usize,
    ) -> Result<TakeResponse, String> {
        let counts = units.iter().map(|unit| match unit {
            Unit::Here(batch) => batch.pieces.len(),
            Unit::Fetch(_) => 1,
        });
        tally.total.set(counts.sum());
        let digits = units.len().to_string().len().max(2);
        let mut written = Written {
            output,
            files: Vec::new(),
            failed,
            placed: Vec::new(),
        };
        for (index, unit) in units.into_iter().enumerate() {
            let number = format!("{:0digits$}", index + 1);
            let done = match unit {
                Unit::Here(batch) => self.write_batch(&plan, &batch, &number, &mut written, tally),
                Unit::Fetch(fetch) => self.write_fetch(&plan, &fetch, &number, &mut written, tally),
            };
            done.map_err(|halt| plan.stopped(halt, &written.output))?;
        }
        if written.files.is_empty() && ready == 0 {
            let reason = written.failed.first().map(|failure| failure.reason.clone());
            return Err(reason.unwrap_or_else(|| "里面没有文件".to_string()));
        }
        if plan.metadata {
            self.write_details(&plan, &mut written)?;
        }
        self.cancellation.checkpoint()?;
        let full = written.output.disk_full();
        let output = written.output.finish().map_err(|halt| match halt {
            Halt::Full => full,
            halt => halt.reason(),
        })?;
        Ok(TakeResponse {
            output: Some(output.display().to_string()),
            files: written.files,
            failed: Vec::new(),
            bytes: tally.bytes.get(),
            picture: None,
        })
    }

    /// 下载一项再写。导出的写完就删，暂存里最多只放着一项。
    fn write_fetch(
        &self,
        plan: &Export<'_>,
        fetch: &Fetch,
        number: &str,
        written: &mut Written<'_>,
        tally: &Tally,
    ) -> Result<(), Halt> {
        self.cancellation.checkpoint().map_err(Halt::Stop)?;
        self.show(tally, &fetch.path);
        let fetched = match plan.finder.download(fetch) {
            Ok(fetched) => fetched,
            Err(reason) => {
                // 取消时插件报的是它自己的说法。
                self.cancellation.checkpoint().map_err(Halt::Stop)?;
                let halt = self.blame_disk(&plan.finder.staging.path(), reason);
                return self.skip(written, tally, fetch.path.clone(), 1, halt);
            }
        };
        let mut batches = Vec::new();
        for place in fetched.places {
            let pieces = place
                .pieces(written.failed, self.cancellation)
                .map_err(Halt::Stop)?;
            batches.push(Batch { place, pieces });
        }
        let count = batches
            .iter()
            .map(|batch| batch.pieces.len())
            .sum::<usize>();
        if count == 0 {
            staging::remove(&fetched.folder);
            let halt = Halt::Skip("下载回来是空的".to_string());
            return self.skip(written, tally, fetch.path.clone(), 1, halt);
        }
        // 下载前当它是一个文件。
        tally.total.set(tally.total.get() - 1 + count);
        if plan.handing {
            let bytes = batches.iter().map(Batch::bytes).sum();
            plan.finder.staging.grow(bytes).map_err(Halt::Stop)?;
        }
        if plan.handing && plan.converter.is_none() {
            for batch in &batches {
                written.files.extend(batch.place.whole());
            }
            tally.step(count);
            self.tell(tally);
            return Ok(());
        }
        let done = batches
            .iter()
            .try_for_each(|batch| self.write_batch(plan, batch, number, written, tally));
        if !plan.handing {
            staging::remove(&fetched.folder);
        }
        done
    }

    /// 写一处的全部文件。只有要整件停下的才交回错误。
    fn write_batch(
        &self,
        plan: &Export<'_>,
        batch: &Batch,
        number: &str,
        written: &mut Written<'_>,
        tally: &Tally,
    ) -> Result<(), Halt> {
        let place = &batch.place;
        let top = match place.kind {
            PlaceKind::File(_) => None,
            _ => {
                let wanted = plan.name(Name::folder(&place.name), number);
                match written.output.open_folder(&wanted) {
                    Ok(name) => Some(name),
                    // 这个文件夹建不了，只算这一项没成。
                    Err(halt) => {
                        let count = batch.pieces.len();
                        return self.skip(written, tally, place.source.clone(), count, halt);
                    }
                }
            }
        };
        // 从压缩包里取出来的文件夹整个交出去，不拆成一个个文件。转了格式的要逐个说清变成了什么，照旧一个个交。
        let whole = top
            .as_ref()
            .filter(|_| plan.handing && plan.converter.is_none())
            .map(|top| TakenFile {
                source: place.source.clone(),
                path: written.output.shown(top),
                ..TakenFile::default()
            });
        let mut any = false;
        for piece in &batch.pieces {
            self.cancellation.checkpoint().map_err(Halt::Stop)?;
            self.show(tally, &piece.source);
            let mut name = Name::file(&piece.name);
            if top.is_none() {
                name = plan.name(name, number);
            }
            let folder = top.clone().unwrap_or_default();
            let folder = piece.folders.iter().fold(folder, |parent, name| {
                join_relative_path(&parent, &Name::folder(name).attempt(1))
            });
            let lent = place.lent.is_some();
            let output = &mut written.output;
            match self.write_piece(plan, piece, lent, name, &folder, output, tally) {
                Ok(file) => {
                    if let Some(inside) = file.inside {
                        written.placed.push((piece.source.clone(), inside));
                    }
                    any = true;
                    if whole.is_none() {
                        written.files.push(file.taken);
                    }
                    tally.step(1);
                    self.tell(tally);
                }
                Err(halt) => self.skip(written, tally, piece.source.clone(), 1, halt)?,
            }
        }
        written.files.extend(whole.filter(|_| any));
        Ok(())
    }

    /// 只碍这一项的记下来接着做，别的交回去停下。
    fn skip(
        &self,
        written: &mut Written<'_>,
        tally: &Tally,
        path: String,
        files: usize,
        halt: Halt,
    ) -> Result<(), Halt> {
        let Halt::Skip(reason) = halt else {
            return Err(halt);
        };
        written.failed.push(TakeFailure { path, reason });
        tally.step(files);
        self.tell(tally);
        Ok(())
    }

    /// 标签、评分和来源写在旁边一个文件里。写不成时素材已经写好了，照样收尾，只说它没带上。
    fn write_details(&self, plan: &Export<'_>, written: &mut Written<'_>) -> Result<(), String> {
        let finder = plan.finder;
        let describe = || {
            let work = Scratch(finder.staging.work_file()?);
            let details = details::describe(self.state, finder.repo, &written.placed)?;
            fs::write(&work.0, details).map_err(io_error)?;
            Ok::<_, String>(work)
        };
        let name = Name::file(details::FILE_NAME);
        let put = describe().map_err(Halt::Skip).and_then(|work| {
            let copying = self.copying(&|_| {});
            written.output.put("", &name, &work.0, &copying)
        });
        match put {
            Ok(_) => Ok(()),
            Err(Halt::Stop(reason)) => Err(reason),
            Err(halt) => {
                written.failed.push(TakeFailure {
                    path: details::FILE_NAME.to_string(),
                    reason: format!("标签和评分没有带上：{}", halt.reason()),
                });
                Ok(())
            }
        }
    }

    fn copying<'b>(&'b self, wrote: &'b dyn Fn(u64)) -> Copying<'b> {
        Copying {
            cancellation: self.cancellation,
            wrote,
        }
    }

    /// 要转就先转到临时文件，再写进输出；临时文件用完就删。
    fn write_piece(
        &self,
        plan: &Export<'_>,
        piece: &Piece,
        lent: bool,
        name: Name,
        folder: &str,
        output: &mut Output,
        tally: &Tally,
    ) -> Result<WrittenFile, Halt> {
        let staging = plan.finder.staging;
        let mut note = None;
        let mut name = name;
        let mut converted = None;
        if let Some(converter) = plan.converter {
            let work = Scratch(staging.work_file().map_err(Halt::Stop)?);
            let spare = Scratch(staging.work_file().map_err(Halt::Stop)?);
            let extension = extension_of(&piece.name);
            let done = converter.apply(&piece.file, &extension, &work.0, &spare.0);
            match done.map_err(|reason| self.blame_disk(&staging.path(), reason))? {
                Converted::AsIs(said) => note = said,
                Converted::Written(extension, said) => {
                    note = said;
                    name = name.with_extension(&extension);
                    converted = Some(work);
                }
            }
        }
        if converted.is_none()
            && plan.handing
            && !lent
            && piece.folders.is_empty()
            && folder.is_empty()
        {
            return Ok(WrittenFile {
                inside: None,
                taken: TakenFile {
                    source: piece.source.clone(),
                    path: piece.file.display().to_string(),
                    converted: false,
                    note,
                },
            });
        }
        let wrote = |bytes: u64| {
            tally.bytes.set(tally.bytes.get() + bytes);
            self.tell(tally);
        };
        let file = converted.as_ref().map_or(&piece.file, |work| &work.0);
        let size = fs::metadata(file).map_or(0, |info| info.len());
        if plan.handing {
            staging.grow(size).map_err(Halt::Stop)?;
        }
        let inside = output.put(folder, &name, file, &self.copying(&wrote))?;
        Ok(WrittenFile {
            taken: TakenFile {
                source: piece.source.clone(),
                path: output.shown(&inside),
                converted: converted.is_some(),
                note,
            },
            inside: Some(inside),
        })
    }

    /// 转不成时分清是这个文件的问题还是盘满了：编码库和插件报的原因各种各样，看剩余空间最准。
    fn blame_disk(&self, folder: &Path, reason: String) -> Halt {
        match (self.free_bytes)(folder) {
            Some(free) if free < NEARLY_FULL => Halt::Full,
            _ => Halt::Skip(reason),
        }
    }
}

/// 转格式的临时文件，用完就删。
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        match fs::remove_file(&self.0) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => crate::app_log!(
                "warn",
                "take",
                "scratchLeft",
                "转格式的临时文件删不掉。",
                serde_json::json!({
                    "path": self.0.display().to_string(),
                    "error": error.to_string(),
                })
            ),
            _ => {}
        }
    }
}
