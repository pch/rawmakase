use super::*;
use std::sync::mpsc::Receiver;

fn edited_png(directory: &Path, name: &str) -> anyhow::Result<PathBuf> {
    let path = directory.join(name);
    image::RgbImage::new(16, 16).save(&path)?;
    Ok(path)
}

fn render_job(id: i64, path: &Path, ahead: bool) -> EditJob {
    EditJob::Render {
        id: PhotoId(id),
        ticket: id as u64,
        path: path.into(),
        copy: None,
        source: EditSource::saved(crate::model::recipe::Recipe {
            unknown: [("photo".to_string(), id.into())].into(),
            ..Default::default()
        }),
        ahead,
        develop: false,
        display: Default::default(),
    }
}

/// Renders that only count themselves, for a job taken from `shared`.
fn counting(
    shared: &Arc<Shared>,
    cache: Option<PreviewCache>,
    wanted: Wanted,
) -> (Renders, Receiver<EditResult>) {
    fn render(
        _: &Path,
        _: &crate::libraries::Libraries,
        _: &EditSource,
        _: Cancel<'_>,
    ) -> anyhow::Result<image::RgbImage> {
        RENDERED.fetch_add(1, Ordering::SeqCst);
        Ok(image::RgbImage::new(4, 4))
    }
    rendering_with(shared, cache, wanted, render)
}

/// Renders with `render`, each on a thread of its own, for a job taken from
/// `shared`.
fn rendering_with(
    shared: &Arc<Shared>,
    cache: Option<PreviewCache>,
    wanted: Wanted,
    render: RenderEdited,
) -> (Renders, Receiver<EditResult>) {
    let (tx, rx) = mpsc::channel();
    let renders = Renders {
        background: None,
        full: None,
        cache: Arc::new(Mutex::new(cache)),
        previews: crate::catalog::preview_cache::Previews::new(PathBuf::new()),
        wanted,
        results: Results {
            tx,
            shared: shared.clone(),
            wake: crate::app::shell::host::noop_wake(),
        },
        render,
        render_ai: render_edited_with_ai,
        profiles: |_| String::new(),
        thumb_stall_timeout: THUMB_STALL_TIMEOUT,
    };
    (renders, rx)
}

static RENDERED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn local_only(_: &Path) -> Option<bool> {
    Some(true)
}

fn step(
    shared: &Shared,
    wanted: &Wanted,
    full_renders: usize,
    cached_local: impl Fn(&Path) -> Option<bool>,
) -> Step {
    let locality = crate::platform::volume::LocalityCache::load();
    next_step(
        shared,
        wanted,
        full_renders,
        || LOCALITY_REFRESH_INTERVAL,
        |dir| locality.target(dir),
        |_state, key| cached_local(key),
        THUMB_STALL_TIMEOUT,
    )
}

fn queued_job(job: EditJob) -> Queued {
    Queued {
        job,
        missed: false,
        dropped: false,
        local: None,
    }
}

#[test]
fn photos_asked_ahead_are_not_rendered_once_they_lost_their_reason() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let path = edited_png(directory.path(), "1.png")?;
    let queued = queued_job;
    // No cache to keep it in: rendered when shown.
    let shared = Arc::<Shared>::default();
    shared.lock().pace = Pace::Full;
    shared.lock().jobs.push(queued(render_job(1, &path, true)));
    let (renders, rx) = counting(&shared, None, Wanted::default());
    renders.start(0);
    assert!(matches!(rx.try_recv(), Ok(EditResult::Kept(PhotoId(1), 1))));
    // Looked up at full pace, started once Develop came to the front.
    let shared = Arc::<Shared>::default();
    shared.lock().jobs.push(queued(render_job(2, &path, true)));
    let cache = PreviewCache::open(&directory.path().join("previews.sqlite3"))?;
    let (renders, rx) = counting(&shared, Some(cache), Wanted::default());
    renders.start(0);
    assert!(matches!(
        rx.try_recv(),
        Ok(EditResult::Skipped(PhotoId(2), 2))
    ));
    assert!(shared.lock().running.is_empty());
    // Its list gone while it was looked up (a miss), before its render began.
    let shared = Arc::<Shared>::default();
    let queue = EditQueue(shared.clone());
    queue.set_pace(Pace::Full);
    queue.send(render_job(4, &path, true))?;
    assert!(matches!(
        step(&shared, &Wanted::default(), 2, local_only),
        Step::Look(0, true)
    ));
    queue.drop_ahead();
    let cache = PreviewCache::open(&directory.path().join("empty.sqlite3"))?;
    let (renders, rx) = counting(&shared, Some(cache), Wanted::default());
    renders.look(0, true);
    assert!(matches!(
        rx.try_recv(),
        Ok(EditResult::Skipped(PhotoId(4), 4))
    ));
    assert!(shared.lock().running.is_empty());
    drop(queue);
    // Closed since it was looked up.
    let shared = Arc::<Shared>::default();
    shared.lock().jobs.push(queued(render_job(3, &path, false)));
    let (renders, rx) = counting(&shared, None, Wanted::default());
    shared.close();
    renders.start(0);
    assert!(rx.try_recv().is_err());
    assert!(shared.lock().running.is_empty());
    assert_eq!(RENDERED.load(Ordering::SeqCst), 0);
    Ok(())
}

#[test]
fn photos_asked_ahead_for_a_list_gone_are_dropped_unless_shown() {
    let directory = Path::new("/nonexistent");
    let (queue, _) = EditQueue::detached();
    let wanted = Wanted::default();
    wanted.lock().unwrap().insert(PhotoId(2));
    queue.set_pace(Pace::Full);
    for (id, ahead) in [(1, true), (2, true)] {
        queue.send(render_job(id, directory, ahead)).unwrap();
    }
    queue.drop_ahead();
    // Sent after the list changed: kept.
    queue.send(render_job(3, directory, true)).unwrap();
    // Not rendered, even at full pace; one shown since is, as a photo shown.
    assert!(matches!(
        step(&queue.0, &wanted, 2, local_only),
        Step::Skip(PhotoId(1), 1)
    ));
    assert!(matches!(
        step(&queue.0, &wanted, 2, local_only),
        Step::Look(0, true)
    ));
    queue.0.lock().jobs.remove(0);
    assert!(matches!(
        step(&queue.0, &wanted, 2, local_only),
        Step::Look(0, true)
    ));
}

/// A file being rendered isn't rendered again beside it, so the two share
/// one Camera Look fit rather than each making it. It is still looked up,
/// and other files render.
#[test]
fn computers_with_less_memory_render_fewer_side_by_side() {
    const GIB: u64 = 1 << 30;
    let renders = |gib: f64| full_renders(Some((gib * GIB as f64) as u64), 17);
    assert_eq!(renders(8.), 2);
    // Less than the label says, as systems keep some back.
    assert_eq!(renders(7.6), 2);
    assert_eq!(renders(12.), 3);
    assert_eq!(renders(16.), 4);
    assert_eq!(renders(64.), 4);
    assert_eq!(renders(4.), 1);
    assert_eq!(renders(1.), 1);
    // Unknown: as an 8 GB computer.
    assert_eq!(full_renders(None, 17), 2);
    // Never more than the full pace's threads.
    assert_eq!(full_renders(Some(64 * GIB), 2), 2);
}

#[test]
fn a_file_is_rendered_once_at_a_time() {
    let (one, other) = (Path::new("/photos/one.NEF"), Path::new("/photos/other.NEF"));
    let wanted = Wanted::default();
    wanted
        .lock()
        .unwrap()
        .extend([PhotoId(1), PhotoId(2), PhotoId(3)]);
    let queued = queued_job;
    let shared = Shared::default();
    {
        let mut state = shared.lock();
        state.pace = Pace::Full;
        // A virtual copy of `one` is rendering.
        state.running.push(Running {
            slot: 0,
            id: PhotoId(1),
            full: true,
            ahead: false,
            remote: false,
            cancel: Arc::default(),
            path: one.into(),
        });
        state.jobs = vec![
            queued(render_job(2, other, false)),
            queued(render_job(3, one, false)),
        ];
    }
    // The latest, another copy of `one`: from the cache only.
    assert!(matches!(
        step(&shared, &wanted, 4, local_only),
        Step::Look(1, false)
    ));
    shared.lock().jobs[1].missed = true;
    // `other` renders beside it.
    assert!(matches!(
        step(&shared, &wanted, 4, local_only),
        Step::Look(0, true)
    ));
    shared.lock().jobs[0].missed = true;
    assert!(matches!(
        step(&shared, &wanted, 4, local_only),
        Step::Render(0)
    ));
    // Once `one`'s render is done, its other copy renders.
    shared.lock().jobs.remove(0);
    shared.lock().running.clear();
    assert!(matches!(
        step(&shared, &wanted, 4, local_only),
        Step::Render(0)
    ));
}

#[test]
fn photos_shown_go_before_the_ones_asked_ahead() {
    let directory = Path::new("/nonexistent");
    let shared = Shared::default();
    let wanted = Wanted::default();
    wanted.lock().unwrap().extend([PhotoId(2), PhotoId(3)]);
    let queued = queued_job;
    {
        let mut state = shared.lock();
        state.pace = Pace::Full;
        state.jobs = vec![
            queued(render_job(1, directory, true)),
            queued(render_job(2, directory, false)),
            // Asked ahead and shown since: as a photo shown.
            queued(render_job(3, directory, true)),
            queued(render_job(4, directory, true)),
        ];
    }
    // The latest photo shown first, then the one before it.
    assert!(matches!(
        step(&shared, &wanted, 2, local_only),
        Step::Look(2, true)
    ));
    shared.lock().jobs[2].missed = true;
    assert!(matches!(
        step(&shared, &wanted, 2, local_only),
        Step::Look(1, true)
    ));
    shared.lock().jobs[1].missed = true;
    assert!(matches!(
        step(&shared, &wanted, 2, local_only),
        Step::Render(2)
    ));
    shared.lock().jobs.remove(2);
    shared.lock().jobs.remove(1);
    // Then the ones asked ahead, in the order asked.
    assert!(matches!(
        step(&shared, &wanted, 2, local_only),
        Step::Look(0, true)
    ));
    // A photo out of view is answered without a render; at the background
    // pace so are the ones asked ahead.
    shared
        .lock()
        .jobs
        .push(queued(render_job(5, directory, false)));
    assert!(matches!(
        step(&shared, &wanted, 2, local_only),
        Step::Skip(PhotoId(5), 5)
    ));
    shared.lock().pace = Pace::Background;
    assert!(matches!(
        step(&shared, &wanted, 2, local_only),
        Step::Skip(PhotoId(1), 1)
    ));
    // With every slot taken a photo shown is still looked up.
    let mut state = shared.lock();
    state.jobs.clear();
    state.jobs.push(queued(render_job(2, directory, false)));
    state.running.push(Running {
        slot: 0,
        id: PhotoId(99),
        full: false,
        ahead: false,
        remote: false,
        cancel: Arc::default(),
        path: PathBuf::from("/elsewhere.png"),
    });
    drop(state);
    assert!(matches!(
        step(&shared, &wanted, 2, local_only),
        Step::Look(0, false)
    ));
}

/// Develop asks again for a photo's preview as its edit changes (the Crop tool,
/// #1330): a request a later one for the same photo replaced is answered
/// without a render.
#[test]
fn a_request_replaced_by_a_later_one_for_the_photo_is_not_rendered() {
    let directory = Path::new("/nonexistent");
    let shared = Shared::default();
    let wanted = Wanted::default();
    wanted.lock().unwrap().extend([PhotoId(1), PhotoId(2)]);
    let queued = queued_job;
    let again = |ticket| {
        let EditJob::Render {
            id,
            path,
            copy,
            source,
            ahead,
            display,
            ..
        } = render_job(1, directory, false)
        else {
            unreachable!()
        };
        EditJob::Render {
            id,
            ticket,
            path,
            copy,
            source,
            ahead,
            develop: true,
            display,
        }
    };
    shared.lock().jobs = vec![
        queued(render_job(1, directory, false)),
        queued(render_job(2, directory, false)),
        queued(again(7)),
    ];
    assert!(matches!(
        step(&shared, &wanted, 2, local_only),
        Step::Skip(PhotoId(1), 1)
    ));
    // The latest request for each photo is left, the latest first.
    assert!(matches!(
        step(&shared, &wanted, 2, local_only),
        Step::Look(1, true)
    ));
}

/// Develop's edit asked for with the Crop tool open is rendered though its
/// photo is out of view (the filmstrip hidden or scrolled away): the catalog
/// may not have that edit yet when the photo is next shown (#1330).
#[test]
fn develop_s_edit_is_rendered_out_of_view() {
    let directory = Path::new("/nonexistent");
    let shared = Shared::default();
    let wanted = Wanted::default();
    let queued = queued_job;
    let mut develop = render_job(1, directory, false);
    if let EditJob::Render { develop, .. } = &mut develop {
        *develop = true;
    }
    shared.lock().jobs = vec![queued(render_job(2, directory, false)), queued(develop)];
    assert!(matches!(
        step(&shared, &wanted, 2, local_only),
        Step::Skip(PhotoId(2), 2)
    ));
    assert!(matches!(
        step(&shared, &wanted, 2, local_only),
        Step::Look(0, true)
    ));
}

/// The results of the render started from `shared`'s only job, up to and
/// including its answer, which comes after any cache failure.
fn render_results(
    render: RenderEdited,
    path: &Path,
    cache: PreviewCache,
) -> anyhow::Result<(Vec<EditResult>, Option<PreviewCache>)> {
    let shared = Arc::<Shared>::default();
    shared.lock().jobs.push(Queued {
        job: render_job(1, path, false),
        missed: false,
        dropped: false,
        local: Some((0, true)),
    });
    let wanted = Wanted::default();
    wanted.lock().unwrap().insert(PhotoId(1));
    let (renders, rx) = rendering_with(&shared, Some(cache), wanted, render);
    renders.start(0);
    let mut results = Vec::new();
    loop {
        let result = rx.recv_timeout(std::time::Duration::from_secs(10))?;
        let answer = !matches!(result, EditResult::CacheError(_));
        results.push(result);
        if answer {
            break;
        }
    }
    let cache = renders.cache.lock().unwrap().take();
    Ok((results, cache))
}

/// A file changed while its edited preview renders (#1302): the render is
/// shown, but not kept, and the refusal is no cache failure.
#[test]
fn a_file_changed_while_its_edited_preview_renders_is_shown_not_kept() -> anyhow::Result<()> {
    /// Changes the file it renders, as a save to it mid-render does.
    fn render(
        path: &Path,
        _: &crate::libraries::Libraries,
        _: &EditSource,
        _: Cancel<'_>,
    ) -> anyhow::Result<image::RgbImage> {
        use std::io::Write;
        std::fs::OpenOptions::new()
            .append(true)
            .open(path)?
            .write_all(b"saved while it rendered")?;
        Ok(image::RgbImage::new(4, 4))
    }
    let directory = tempfile::tempdir()?;
    let path = edited_png(directory.path(), "1.png")?;
    let (original, rendered) = (std::fs::read(&path)?, Stamp::read(&path)?);
    let modified = std::fs::metadata(&path)?.modified()?;
    let cache = PreviewCache::open(&directory.path().join("previews.sqlite3"))?;
    let (results, cache) = render_results(render, &path, cache)?;
    assert!(
        matches!(results[..], [EditResult::Ready(PhotoId(1), 1, _)]),
        "{:?}",
        results.iter().map(describe).collect::<Vec<_>>()
    );
    // Put back as it was rendered, the file would find a preview kept for it.
    std::fs::write(&path, original)?;
    std::fs::File::options()
        .write(true)
        .open(&path)?
        .set_modified(modified)?;
    assert_eq!(Stamp::read(&path)?, rendered);
    let EditJob::Render { source, .. } = render_job(1, &path, false) else {
        unreachable!()
    };
    let tag = source.preview_tag(plain_of(&source));
    assert!(cache.unwrap().load_tagged(&path, &tag)?.is_none(), "kept");
    Ok(())
}

/// A render the cache can't keep is still shown, and the failure reported.
#[test]
fn an_edited_preview_the_cache_fails_to_keep_is_reported() -> anyhow::Result<()> {
    fn render(
        _: &Path,
        _: &crate::libraries::Libraries,
        _: &EditSource,
        _: Cancel<'_>,
    ) -> anyhow::Result<image::RgbImage> {
        // Larger than the cache keeps.
        Ok(image::RgbImage::new(2048, 8))
    }
    let directory = tempfile::tempdir()?;
    let path = edited_png(directory.path(), "1.png")?;
    let cache = PreviewCache::open(&directory.path().join("previews.sqlite3"))?;
    let (results, _) = render_results(render, &path, cache)?;
    assert!(
        matches!(
            results[..],
            [
                EditResult::CacheError(_),
                EditResult::Ready(PhotoId(1), 1, _)
            ]
        ),
        "{:?}",
        results.iter().map(describe).collect::<Vec<_>>()
    );
    Ok(())
}

/// Offers `image`, rendered from `path` as `stamp`, to [`Renders::store`],
/// and gives what it sent and whether the preview was kept.
fn stored(
    path: &Path,
    stamp: &Stamp,
    image: &image::RgbImage,
    cache: PreviewCache,
) -> anyhow::Result<(Vec<EditResult>, bool)> {
    let (renders, rx) = rendering_with(
        &Arc::<Shared>::default(),
        Some(cache),
        Wanted::default(),
        |_, _, _, _| unreachable!(),
    );
    renders.store(path, "edit-1", "edit-1", stamp, image);
    let sent = rx.try_iter().collect();
    let cache = renders.cache.lock().unwrap().take().unwrap();
    Ok((sent, cache.load_tagged(path, "edit-1")?.is_some()))
}

/// A file changed or removed since it rendered gets no preview, and that is
/// no cache failure.
#[test]
fn storing_an_edited_preview_of_a_changed_or_removed_file_is_no_failure() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let path = edited_png(directory.path(), "1.png")?;
    let image = image::RgbImage::new(4, 4);
    let open = || PreviewCache::open(&directory.path().join("previews.sqlite3"));
    let rendered = Stamp::read(&path)?;
    {
        use std::io::Write;
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)?
            .write_all(b"saved while it rendered")?;
    }
    let (sent, kept) = stored(&path, &rendered, &image, open()?)?;
    assert!(
        sent.is_empty(),
        "{:?}",
        sent.iter().map(describe).collect::<Vec<_>>()
    );
    assert!(!kept);
    let rendered = Stamp::read(&path)?;
    std::fs::remove_file(&path)?;
    let (sent, kept) = stored(&path, &rendered, &image, open()?)?;
    assert!(
        sent.is_empty(),
        "{:?}",
        sent.iter().map(describe).collect::<Vec<_>>()
    );
    assert!(!kept);
    Ok(())
}

/// A file whose folder became unreadable since it rendered gets no preview,
/// and that is no cache failure either.
#[cfg(unix)]
#[test]
fn storing_an_edited_preview_of_an_unreachable_file_is_no_failure() -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    /// Opens the folder again, so the temporary directory can be removed.
    struct Reopen<'a>(&'a Path);
    impl Drop for Reopen<'_> {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(self.0, std::fs::Permissions::from_mode(0o755));
        }
    }
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("shoot");
    std::fs::create_dir(&folder)?;
    let path = edited_png(&folder, "1.png")?;
    let rendered = Stamp::read(&path)?;
    let cache = PreviewCache::open(&directory.path().join("previews.sqlite3"))?;
    let reopen = Reopen(&folder);
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o000))?;
    // Root reads the file regardless, and has nothing to check here.
    if Stamp::read(&path).is_err() {
        let (renders, rx) = rendering_with(
            &Arc::<Shared>::default(),
            Some(cache),
            Wanted::default(),
            |_, _, _, _| unreachable!(),
        );
        renders.store(
            &path,
            "edit-1",
            "edit-1",
            &rendered,
            &image::RgbImage::new(4, 4),
        );
        let sent: Vec<_> = rx.try_iter().collect();
        assert!(
            sent.is_empty(),
            "{:?}",
            sent.iter().map(describe).collect::<Vec<_>>()
        );
        drop(reopen);
        let cache = renders.cache.lock().unwrap().take().unwrap();
        assert!(cache.load_tagged(&path, "edit-1")?.is_none(), "kept");
    } else {
        drop(reopen);
    }
    assert_eq!(
        std::fs::metadata(&folder)?.permissions().mode() & 0o777,
        0o755
    );
    Ok(())
}

/// A preview the cache can't keep is reported as a cache failure.
#[test]
fn storing_an_oversized_edited_preview_is_a_cache_failure() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let path = edited_png(directory.path(), "1.png")?;
    let cache = PreviewCache::open(&directory.path().join("previews.sqlite3"))?;
    let (sent, kept) = stored(
        &path,
        &Stamp::read(&path)?,
        &image::RgbImage::new(2048, 8),
        cache,
    )?;
    assert!(
        matches!(sent[..], [EditResult::CacheError(_)]),
        "{:?}",
        sent.iter().map(describe).collect::<Vec<_>>()
    );
    assert!(!kept);
    Ok(())
}

/// While embedded thumbnails are pending, visible Library edited previews still
/// check the local cache (`Look(i, false)`) without launching renders, Develop's
/// own edits still render immediately, and in-flight `ahead` renders are
/// cancelled based on current visibility (`wanted`).
#[test]
fn pending_thumbnails_yield_library_renders_and_cancel_ahead_renders() {
    let dir = Path::new("/local");
    let wanted = Wanted::default();
    wanted.lock().unwrap().extend([PhotoId(1), PhotoId(11)]);
    let shared = Arc::new(Shared {
        state: Mutex::default(),
        changed: Condvar::new(),
        wanted: wanted.clone(),
    });
    let queue = EditQueue(shared.clone());
    queue.set_pace(Pace::Full);
    queue.send(render_job(1, dir, false)).unwrap();

    let offscreen_ahead_cancel = Arc::new(AtomicBool::new(false));
    let now_visible_ahead_cancel = Arc::new(AtomicBool::new(false));
    let visible_cancel = Arc::new(AtomicBool::new(false));
    {
        let mut state = shared.lock();
        // Started ahead and still off-screen (PhotoId(10) not in `wanted`):
        // must be cancelled.
        state.running.push(Running {
            slot: 1,
            id: PhotoId(10),
            full: true,
            ahead: true,
            remote: false,
            cancel: offscreen_ahead_cancel.clone(),
            path: PathBuf::from("/local/ahead_offscreen.ARW"),
        });
        // Started ahead, then scrolled into view (PhotoId(11) now in `wanted`):
        // must NOT be cancelled.
        state.running.push(Running {
            slot: 2,
            id: PhotoId(11),
            full: true,
            ahead: true,
            remote: false,
            cancel: now_visible_ahead_cancel.clone(),
            path: PathBuf::from("/local/ahead_visible.ARW"),
        });
        // Non-ahead visible render: must NOT be cancelled.
        state.running.push(Running {
            slot: 3,
            id: PhotoId(12),
            full: true,
            ahead: false,
            remote: false,
            cancel: visible_cancel.clone(),
            path: PathBuf::from("/local/visible.ARW"),
        });
    }

    queue.set_thumbnails_pending(true);
    // Raising the gate alone does not cancel ahead renders until the viewport
    // pass commits (`cancel_offscreen_ahead`), preventing a partially published
    // grid pass from cancelling a cell drawn later in the same frame.
    assert!(!offscreen_ahead_cancel.load(Ordering::Relaxed));
    queue.cancel_offscreen_ahead();
    assert!(
        offscreen_ahead_cancel.load(Ordering::Relaxed),
        "in-flight off-screen ahead render must cancel once viewport visibility commits"
    );
    assert!(
        !now_visible_ahead_cancel.load(Ordering::Relaxed),
        "ahead render that became visible must not be cancelled"
    );
    assert!(
        !visible_cancel.load(Ordering::Relaxed),
        "in-flight visible render must not be cancelled"
    );

    // If the now-visible ahead render later scrolls off-screen while thumbnail
    // pressure stays continuously `true`, `cancel_offscreen_ahead()` cancels it.
    wanted.lock().unwrap().remove(&PhotoId(11));
    queue.cancel_offscreen_ahead();
    assert!(
        now_visible_ahead_cancel.load(Ordering::Relaxed),
        "ahead render that scrolled off-screen must cancel under existing thumbnail pressure"
    );

    // Visible Library photo: cache lookup only (`render = false`), no render on miss.
    assert!(matches!(
        step(&shared, &wanted, 4, local_only),
        Step::Look(0, false)
    ));
    shared.lock().jobs[0].missed = true;

    // Develop's own edit still renders even while Library thumbnails are pending.
    let mut develop = render_job(2, dir, false);
    if let EditJob::Render { develop, .. } = &mut develop {
        *develop = true;
    }
    queue.send(develop).unwrap();
    assert!(matches!(
        step(&shared, &wanted, 4, local_only),
        Step::Look(1, true)
    ));
    shared.lock().jobs.remove(1);

    // If `start()` runs after thumbnails became pending (race between `look`
    // and `set_thumbnails_pending(true)`), it keeps the job queued as missed
    // without launching a render.
    let (renders, rx) = counting(&shared, None, wanted.clone());
    renders.start(0);
    assert!(rx.try_recv().is_err());
    assert_eq!(shared.lock().jobs.len(), 1);
    assert!(shared.lock().jobs[0].missed);

    // If thumbnail workers stall past `thumb_stall_timeout` with zero progress,
    // visible edited previews resume instead of waiting forever.
    shared.lock().thumbs_pending_since =
        Some(std::time::Instant::now() - THUMB_STALL_TIMEOUT - Duration::from_secs(1));
    assert!(matches!(
        step(&shared, &wanted, 4, local_only),
        Step::Render(0)
    ));
    // Active thumbnail progress resets the stall window, re-engaging yield.
    queue.note_thumbnail_progress();
    assert!(shared.lock().thumbs_pending_since.unwrap().elapsed() < THUMB_STALL_TIMEOUT);

    // Once thumbnails drain, the queued visible miss renders immediately.
    queue.set_thumbnails_pending(false);
    assert!(matches!(
        step(&shared, &wanted, 4, local_only),
        Step::Render(0)
    ));
}

/// Non-local (network/SMB) mounts skip off-screen `ahead` renders with
/// `Step::Kept` without touching the cache, cap concurrent remote renders to
/// [`REMOTE_RENDERS`], and run remote renders on the background pool (`full: false`)
/// while local renders still run alongside at full pace.
#[test]
fn remote_mounts_skip_ahead_and_cap_concurrent_renders() -> anyhow::Result<()> {
    let nas_a = Path::new("/Volumes/NAS/a.ARW");
    let nas_b = Path::new("/Volumes/NAS/b.ARW");
    let nas_ahead = Path::new("/Volumes/NAS/ahead.ARW");
    let local = Path::new("/Users/me/local.ARW");
    let locality = |p: &Path| Some(!p.starts_with("/Volumes/NAS"));

    let shared = Arc::<Shared>::default();
    let queue = EditQueue(shared.clone());
    let wanted = Wanted::default();
    wanted
        .lock()
        .unwrap()
        .extend([PhotoId(1), PhotoId(2), PhotoId(3)]);
    queue.set_pace(Pace::Full);
    queue.send(render_job(4, nas_ahead, true))?;
    queue.send(render_job(3, local, false))?;
    queue.send(render_job(2, nas_b, false))?;
    queue.send(render_job(1, nas_a, false))?;

    // Uncached locality still performs the local preview-cache lookup first
    // (`Look(3, false)`) instead of blocking on a locality probe.
    assert!(matches!(
        step(&shared, &wanted, 4, |_| None),
        Step::Look(3, false)
    ));

    // Once locality is known, first remote visible photo (`nas_a`) can render.
    assert!(matches!(
        step(&shared, &wanted, 4, locality),
        Step::Look(3, true)
    ));
    // Simulate `nas_a` running on the remote slot (`remote: true, full: false`).
    shared.lock().jobs.remove(3);
    shared.lock().running.push(Running {
        slot: 0,
        id: PhotoId(1),
        full: false,
        ahead: false,
        remote: true,
        cancel: Arc::default(),
        path: nas_a.into(),
    });

    // Second remote visible photo (`nas_b`) still checks the local cache
    // (`render = false`), then waits for the single remote slot.
    assert!(matches!(
        step(&shared, &wanted, 4, locality),
        Step::Look(2, false)
    ));
    shared.lock().jobs[2].missed = true;

    // Local visible photo (`local`) can still render alongside the remote render.
    assert!(matches!(
        step(&shared, &wanted, 4, locality),
        Step::Look(1, true)
    ));
    shared.lock().jobs.remove(1);

    // Off-screen `ahead` job on NAS answers `Kept` directly without `Look` or `Render`.
    assert!(matches!(
        step(&shared, &wanted, 4, locality),
        Step::Kept(PhotoId(4), 4)
    ));

    // Once the first remote render finishes, `nas_b` takes the remote slot.
    shared.lock().running.clear();
    assert!(matches!(
        step(&shared, &wanted, 4, locality),
        Step::Render(0)
    ));

    // Verify `start()` schedules a remote job with `remote: true, full: false`.
    let dir = tempfile::tempdir()?;
    let file = edited_png(dir.path(), "remote.png")?;
    let shared = Arc::<Shared>::default();
    let wanted = Wanted::default();
    wanted.lock().unwrap().insert(PhotoId(9));
    {
        let mut state = shared.lock();
        state.pace = Pace::Full;
        state.jobs.push(Queued {
            job: render_job(9, &file, false),
            missed: true,
            dropped: false,
            local: Some((0, false)),
        });
    }
    static STARTED: AtomicBool = AtomicBool::new(false);
    static RELEASE: AtomicBool = AtomicBool::new(false);
    fn hold_render(
        _: &Path,
        _: &crate::libraries::Libraries,
        _: &EditSource,
        _: Cancel<'_>,
    ) -> anyhow::Result<image::RgbImage> {
        STARTED.store(true, Ordering::SeqCst);
        while !RELEASE.load(Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        Ok(image::RgbImage::new(4, 4))
    }
    let (renders, rx) = rendering_with(&shared, None, wanted, hold_render);
    renders.start(0);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !STARTED.load(Ordering::SeqCst) {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    {
        let state = shared.lock();
        assert_eq!(state.running.len(), 1);
        assert!(state.running[0].remote);
        assert!(!state.running[0].full);
    }
    RELEASE.store(true, Ordering::SeqCst);
    assert!(matches!(
        rx.recv_timeout(std::time::Duration::from_secs(5))?,
        EditResult::Ready(PhotoId(9), 9, _)
    ));
    Ok(())
}

/// A stalled cold locality probe on one mount never blocks cache hits,
/// conversions, or local renders on the edit scheduler thread; once the probe
/// returns, remote concurrency limits still apply.
#[test]
fn stalled_locality_probe_does_not_block_cache_hits_converts_or_local_renders() -> anyhow::Result<()>
{
    let dir = tempfile::tempdir()?;
    let smb_dir = dir.path().join("smb_mount");
    let local_dir = dir.path().join("local_mount");
    std::fs::create_dir_all(&smb_dir)?;
    std::fs::create_dir_all(&local_dir)?;
    let smb_miss = edited_png(&smb_dir, "miss.png")?;
    let smb_cached = edited_png(&smb_dir, "cached.png")?;
    let local_file = edited_png(&local_dir, "local.png")?;

    let previews =
        crate::catalog::preview_cache::Previews::new(dir.path().join("previews.sqlite3"));
    let mut cache = previews.open()?;
    let cached_job = render_job(2, &smb_cached, false);
    if let EditJob::Render { source, .. } = &cached_job {
        cache.store_tagged(
            &smb_cached,
            &source.tag(),
            &source.preview_tag(plain_of(source)),
            &Stamp::read(&smb_cached)?,
            &image::RgbImage::new(4, 4),
        )?;
    }
    drop(cache);

    let (probe_started_tx, probe_started_rx) = mpsc::channel();
    let (probe_release_tx, probe_release_rx) = mpsc::channel();
    let probe_release_rx = Arc::new(Mutex::new(probe_release_rx));
    let smb_dir_probe = smb_dir;
    let probe_started_tx = Arc::new(Mutex::new(Some(probe_started_tx)));

    fn ok_render(
        _: &Path,
        _: &crate::libraries::Libraries,
        _: &EditSource,
        _: Cancel<'_>,
    ) -> anyhow::Result<image::RgbImage> {
        Ok(image::RgbImage::new(4, 4))
    }

    let wanted = Wanted::default();
    wanted
        .lock()
        .unwrap()
        .extend([PhotoId(1), PhotoId(2), PhotoId(3)]);
    let (queue, rx, thread) = spawn_edited_with_locality(
        previews,
        wanted,
        crate::app::shell::host::noop_wake(),
        ok_render,
        render_edited_with_ai,
        |_| String::new(),
        |_locality, dir| crate::platform::volume::LocalityTarget::for_test_key(dir.to_path_buf()),
        move |_target, dir| {
            if dir == smb_dir_probe {
                if let Some(tx) = probe_started_tx.lock().unwrap().take() {
                    let _ = tx.send(());
                }
                let _ = probe_release_rx.lock().unwrap().recv();
                (false, true)
            } else {
                (true, true)
            }
        },
        LOCALITY_REFRESH_INTERVAL,
    );
    queue.set_pace(Pace::Full);
    // Start a cache-miss job on `smb_dir` so its detached locality probe enters
    // and blocks on `probe_release_rx`.
    queue.send(render_job(1, &smb_miss, false))?;
    probe_started_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("smb locality probe did not start");

    // While the SMB probe is stalled:
    // 1. A cached photo on the SAME SMB mount hits SQLite and returns Ready.
    // 2. A Convert job completes immediately.
    // 3. A local render on another mount probes and renders immediately.
    queue.send(cached_job)?;
    queue.send(EditJob::Convert {
        id: PhotoId(99),
        ticket: 99,
        image: image::RgbImage::new(2, 2),
        display: DisplayProfile::default(),
    })?;
    queue.send(render_job(3, &local_file, false))?;

    let mut got = HashSet::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while got.len() < 3 {
        let rem = deadline.saturating_duration_since(std::time::Instant::now());
        match rx.recv_timeout(rem)? {
            EditResult::Ready(id, _, _) => {
                assert_ne!(id, PhotoId(1), "stalled SMB miss must wait for its probe");
                got.insert(id);
            }
            other => panic!(
                "unexpected result while probe stalled: {}",
                describe(&other)
            ),
        }
    }
    assert!(got.contains(&PhotoId(2)));
    assert!(got.contains(&PhotoId(99)));
    assert!(got.contains(&PhotoId(3)));

    // Release the SMB probe: job 1 now finishes as well.
    probe_release_tx.send(())?;
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(5))?,
        EditResult::Ready(PhotoId(1), 1, _)
    ));
    queue.close();
    thread.join().unwrap();
    Ok(())
}

/// Waking from idle after the locality cache expires returns
/// `Step::RefreshLocality` before any locality-dependent admission, and
/// refreshing invalidates cached locality on already-queued jobs without
/// discarding their `missed` flag.
#[test]
fn locality_refresh_runs_after_idle_and_expires_queued_job_locality() {
    let shared = Arc::<Shared>::default();
    let queue = EditQueue(shared.clone());
    let wanted = Wanted::default();
    wanted.lock().unwrap().insert(PhotoId(1));
    queue.set_pace(Pace::Full);

    // Simulate a job that missed the cache while remote (`local: Some((0, false))`)
    // and is waiting behind an active remote render.
    {
        let mut state = shared.lock();
        state.running.push(Running {
            slot: 0,
            id: PhotoId(99),
            full: false,
            ahead: false,
            remote: true,
            cancel: Arc::default(),
            path: PathBuf::from("/mnt/nas/other.ARW"),
        });
        state.jobs.push(Queued {
            job: render_job(1, Path::new("/mnt/photos/a.ARW"), false),
            missed: true,
            dropped: false,
            local: Some((0, false)),
        });
    }

    // Before refresh, with `locality_refresh_in() == Duration::ZERO`,
    // `next_step` returns `Step::RefreshLocality` before making any
    // locality-dependent decision.
    let mut locality = crate::platform::volume::LocalityCache::load();
    assert!(matches!(
        next_step(
            &shared,
            &wanted,
            4,
            || Duration::ZERO,
            |dir| locality.target(dir),
            |state, key| state.locality_known.get(key).copied(),
            THUMB_STALL_TIMEOUT,
        ),
        Step::RefreshLocality
    ));

    // Refreshing advances `locality_gen` and clears `locality_known`, keeping
    // `missed = true` so the preview-cache lookup is not repeated.
    let (renders, _rx) = counting(&shared, None, wanted.clone());
    renders.refresh_locality(&mut locality);
    assert_eq!(shared.lock().locality_gen, 1);
    assert!(shared.lock().jobs[0].missed);

    // The stale `Some((0, false))` on the queued job is ignored; if the mount
    // is now classified local under generation 1, job 1 renders immediately
    // even while the remote slot is still occupied.
    let key = locality.target(Path::new("/mnt/photos")).key;
    shared.lock().locality_known.insert(key, true);
    assert!(matches!(
        next_step(
            &shared,
            &wanted,
            4,
            || LOCALITY_REFRESH_INTERVAL,
            |dir| locality.target(dir),
            |state, key| state.locality_known.get(key).copied(),
            THUMB_STALL_TIMEOUT,
        ),
        Step::Render(0)
    ));
}

/// Off-screen `ahead` work must not steal the final render slot while an
/// eligible visible miss is being classified, and advancing `locality_gen`
/// retires an old in-flight probe reservation so a replacement mount at the
/// same path can be probed immediately.
#[test]
fn last_slot_reserved_for_probing_visible_miss_and_new_epoch_retires_stalled_probe() {
    let locality = crate::platform::volume::LocalityCache::load();
    let shared = Arc::<Shared>::default();
    let wanted = Wanted::default();
    wanted.lock().unwrap().insert(PhotoId(1));

    let smb_key = PathBuf::from("/mnt/nas");
    let local_key = PathBuf::from("/local");
    {
        let mut state = shared.lock();
        state.pace = Pace::Full;
        state.locality_known.insert(local_key, true);
        state.probing_locality.insert(smb_key, vec![0]);
        state.active_probes = 1;
        state.jobs.push(Queued {
            job: render_job(2, Path::new("/local/ahead.ARW"), true),
            missed: true,
            dropped: false,
            local: Some((0, true)),
        });
        state.jobs.push(Queued {
            job: render_job(1, Path::new("/mnt/nas/visible.ARW"), false),
            missed: true,
            dropped: false,
            local: None,
        });
    }

    // With 2 slots (`full_renders = 2`), the local ahead job MAY use the spare
    // slot while the visible miss awaits its probe (leaving 1 slot reserved).
    assert!(matches!(
        next_step(
            &shared,
            &wanted,
            2,
            || LOCALITY_REFRESH_INTERVAL,
            |dir| crate::platform::volume::LocalityTarget::for_test_key(dir.to_path_buf()),
            |state, key| state.locality_known.get(key).copied(),
            THUMB_STALL_TIMEOUT,
        ),
        Step::Render(0)
    ));

    // With 1 slot (`full_renders = 1`), the ahead job cannot take the only
    // slot; a remote ahead job still resolves to `Step::Kept` without taking a
    // slot.
    {
        let mut state = shared.lock();
        state.jobs.push(Queued {
            job: render_job(3, Path::new("/mnt/other_smb/ahead.ARW"), true),
            missed: false,
            dropped: false,
            local: Some((0, false)),
        });
    }
    assert!(matches!(
        next_step(
            &shared,
            &wanted,
            1,
            || LOCALITY_REFRESH_INTERVAL,
            |dir| crate::platform::volume::LocalityTarget::for_test_key(dir.to_path_buf()),
            |state, key| state.locality_known.get(key).copied(),
            THUMB_STALL_TIMEOUT,
        ),
        Step::Kept(PhotoId(3), 3)
    ));

    // After `refresh_locality` bumps `locality_gen` to 1, the stalled probe
    // reservation from generation 0 at `/mnt/nas` no longer blocks a fresh
    // probe for `/mnt/nas` in generation 1.
    let mut loc = locality;
    let (renders, _rx) = counting(&shared, None, wanted.clone());
    renders.refresh_locality(&mut loc);
    assert_eq!(shared.lock().locality_gen, 1);
    assert!(matches!(
        next_step(
            &shared,
            &wanted,
            1,
            || LOCALITY_REFRESH_INTERVAL,
            |dir| crate::platform::volume::LocalityTarget::for_test_key(dir.to_path_buf()),
            |state, key| state.locality_known.get(key).copied(),
            THUMB_STALL_TIMEOUT,
        ),
        Step::ProbeLocality { generation: 1, .. }
    ));
    assert_eq!(shared.lock().active_probes, 2);

    // If the generation-1 probe completes without caching while generation 0
    // remains hung, clearing only generation 1 leaves `[0]`, so another
    // directory on `/mnt/nas` can still probe in generation 1.
    {
        let mut state = shared.lock();
        state
            .probing_locality
            .insert(PathBuf::from("/mnt/nas"), vec![0]);
        state.active_probes = 1;
    }
    assert!(matches!(
        next_step(
            &shared,
            &wanted,
            1,
            || LOCALITY_REFRESH_INTERVAL,
            |dir| crate::platform::volume::LocalityTarget::for_test_key(dir.to_path_buf()),
            |state, key| state.locality_known.get(key).copied(),
            THUMB_STALL_TIMEOUT,
        ),
        Step::ProbeLocality { generation: 1, .. }
    ));
    assert_eq!(shared.lock().active_probes, 2);

    // A third refresh on the same persistently stalled mount hits
    // `MAX_PROBES_PER_KEY` (2) and does not spawn a third hung thread for
    // `/mnt/nas`: inserting `/healthy` at index 0 ensures the reverse scan
    // visits `/mnt/nas` first, skips it, and probes `/healthy` instead.
    renders.refresh_locality(&mut loc);
    assert_eq!(shared.lock().locality_gen, 2);
    {
        let mut state = shared.lock();
        state.jobs.insert(
            0,
            Queued {
                job: render_job(4, Path::new("/healthy/local.ARW"), false),
                missed: true,
                dropped: false,
                local: None,
            },
        );
    }
    wanted.lock().unwrap().insert(PhotoId(4));
    assert!(matches!(
        next_step(
            &shared,
            &wanted,
            1,
            || LOCALITY_REFRESH_INTERVAL,
            |dir| crate::platform::volume::LocalityTarget::for_test_key(dir.to_path_buf()),
            |state, key| state.locality_known.get(key).copied(),
            THUMB_STALL_TIMEOUT,
        ),
        Step::ProbeLocality { ref dir, generation: 2, .. } if dir == Path::new("/healthy")
    ));
    assert_eq!(shared.lock().active_probes, 3);

    // Even if `MAX_LOCALITY_PROBES` is saturated by hung mounts elsewhere, an
    // unprobed mount inserted before the hung jobs falls back conservatively to
    // remote (`local: false`, subject to `REMOTE_RENDERS = 1` and skipping
    // ahead work) instead of starving, while hung keys stay excluded.
    {
        let mut state = shared.lock();
        state.active_probes = MAX_LOCALITY_PROBES;
        state.jobs.insert(
            0,
            Queued {
                job: render_job(5, Path::new("/other_healthy/local.ARW"), false),
                missed: true,
                dropped: false,
                local: None,
            },
        );
    }
    wanted.lock().unwrap().insert(PhotoId(5));
    assert!(matches!(
        next_step(
            &shared,
            &wanted,
            1,
            || LOCALITY_REFRESH_INTERVAL,
            |dir| crate::platform::volume::LocalityTarget::for_test_key(dir.to_path_buf()),
            |state, key| state.locality_known.get(key).copied(),
            THUMB_STALL_TIMEOUT,
        ),
        Step::Render(0)
    ));
    assert_eq!(shared.lock().jobs[0].local, Some((2, false)));
}

fn describe(result: &EditResult) -> String {
    match result {
        EditResult::Ready(id, ticket, _) => format!("Ready({id:?}, {ticket})"),
        EditResult::Kept(id, ticket) => format!("Kept({id:?}, {ticket})"),
        EditResult::Skipped(id, ticket) => format!("Skipped({id:?}, {ticket})"),
        EditResult::Failed(id, ticket) => format!("Failed({id:?}, {ticket})"),
        EditResult::CacheError(error) => format!("CacheError({error})"),
    }
}

#[test]
fn earlier_lightroom_preview_only_matches_the_files_orientation() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = edited_png(dir.path(), "photo.png")?;
    let source =
        |orientation| EditSource::Lightroom("s = { Exposure2012 = 1 }".into(), orientation);
    let old = source(None);
    let mut cache = PreviewCache::open(&dir.path().join("previews.sqlite3"))?;
    cache.store_tagged(
        &path,
        &old.tag(),
        &old.preview_tag(PreviewAi::Off),
        &Stamp::read(&path)?,
        &image::RgbImage::new(10, 8),
    )?;
    for (code, size) in [("AB", (10, 8)), ("BC", (8, 10))] {
        let mut job = render_job(1, &path, false);
        let EditJob::Render { source: edit, .. } = &mut job else {
            unreachable!()
        };
        *edit = source(crate::lr_develop::orientation(code));
        assert_ne!(edit.tag(), old.tag());
        let shared = Arc::<Shared>::default();
        shared.lock().jobs.push(queued_job(job));
        let wanted = Wanted::default();
        wanted.lock().unwrap().insert(PhotoId(1));
        let (renders, rx) = rendering_with(&shared, Some(cache), wanted, |_, _, _, _| {
            Ok(image::RgbImage::new(8, 10))
        });
        renders.look(0, true);
        let result = rx.recv_timeout(Duration::from_secs(5))?;
        let EditResult::Ready(_, _, image) = result else {
            panic!("{}", describe(&result))
        };
        assert_eq!(image.dimensions(), size);
        cache = renders.cache.lock().unwrap().take().unwrap();
    }
    Ok(())
}

#[test]
fn cached_edited_preview_hits_without_statting_original() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = edited_png(dir.path(), "cached.png")?;
    let job = render_job(1, &path, false);
    let EditJob::Render { source, .. } = &job else {
        unreachable!();
    };
    let mut cache = PreviewCache::open(&dir.path().join("previews.sqlite3"))?;
    let im = image::RgbImage::from_pixel(10, 8, image::Rgb([70, 80, 90]));
    cache.store_tagged(
        &path,
        &source.tag(),
        &source.preview_tag(plain_of(source)),
        &Stamp::read(&path)?,
        &im,
    )?;
    // Rewrite the original on disk: `Renders::look` should trust the cached
    // row without `stat`ting the source file.
    std::fs::write(&path, b"rewritten file with different size")?;
    let shared = Arc::<Shared>::default();
    shared.lock().jobs.push(queued_job(job));
    let wanted = Wanted::default();
    wanted.lock().unwrap().insert(PhotoId(1));
    fn panic_render(
        _: &Path,
        _: &crate::libraries::Libraries,
        _: &EditSource,
        _: Cancel<'_>,
    ) -> anyhow::Result<image::RgbImage> {
        panic!("warm edited preview hit must not stat-invalidate and re-render")
    }
    let (renders, rx) = rendering_with(&shared, Some(cache), wanted, panic_render);
    renders.look(0, true);
    match rx.recv_timeout(Duration::from_secs(5))? {
        EditResult::Ready(PhotoId(1), 1, image) => assert_eq!(image.dimensions(), (10, 8)),
        other => panic!(
            "expected cached edited preview hit, got {}",
            describe(&other)
        ),
    }
    Ok(())
}

#[test]
fn invalidate_file_and_validate_stamp_run_ahead_of_lookups_and_notify_on_mismatch()
-> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("previews.sqlite3");
    let previews = Previews::new(db);
    let path = edited_png(dir.path(), "photo.png")?;
    let job = render_job(1, &path, false);
    let EditJob::Render { source, .. } = &job else {
        unreachable!();
    };
    let old_stamp = Stamp::read(&path)?;
    {
        let mut cache = previews.open()?;
        let old = image::RgbImage::from_pixel(10, 8, image::Rgb([10, 20, 30]));
        cache.store(&path, &old_stamp, &old)?;
        cache.store_tagged(
            &path,
            &source.tag(),
            &source.preview_tag(plain_of(source)),
            &old_stamp,
            &old,
        )?;
    }
    let wanted = Wanted::default();
    wanted.lock().unwrap().insert(PhotoId(1));
    fn fresh_render(
        _: &Path,
        _: &crate::libraries::Libraries,
        _: &EditSource,
        _: Cancel<'_>,
    ) -> anyhow::Result<image::RgbImage> {
        Ok(image::RgbImage::from_pixel(22, 16, image::Rgb([1, 2, 3])))
    }
    let (tx, rx, thread) = spawn_edited_with(
        previews.clone(),
        wanted,
        crate::app::shell::host::noop_wake(),
        fresh_render,
    );

    // Matching live stamp purges nothing and does not notify.
    tx.validate_stamp(path.clone(), old_stamp);
    tx.send(render_job(1, &path, false))?;
    match rx.recv_timeout(Duration::from_secs(5))? {
        EditResult::Ready(PhotoId(1), 1, image) => assert_eq!(image.dimensions(), (10, 8)),
        other => panic!("expected old cached hit, got {}", describe(&other)),
    }
    assert!(tx.take_invalidated().is_empty());

    // Mismatched live stamp (e.g. Develop opened a silently overwritten file)
    // purges stale rows ahead of the next lookup and notifies the UI.
    std::fs::write(&path, b"externally rewritten file")?;
    let new_stamp = Stamp::read(&path)?;
    tx.validate_stamp(path.clone(), new_stamp);
    tx.send(render_job(1, &path, false))?;
    match rx.recv_timeout(Duration::from_secs(5))? {
        EditResult::Ready(PhotoId(1), 1, image) => assert_eq!(image.dimensions(), (22, 16)),
        other => panic!(
            "expected fresh render after validate_stamp, got {}",
            describe(&other)
        ),
    }
    assert_eq!(tx.take_invalidated(), vec![(path.clone(), true)]);
    assert!(
        previews.open()?.load_cached(&path)?.is_none(),
        "stale embedded thumbnail row should also be purged"
    );

    // `invalidate_rewritten` spares rows matching `keep_stamp` and always
    // notifies after the purge completes (with `renew_thumb = false` because
    // the caller already marked thumbnails for renewal).
    let fresh_thumb = image::RgbImage::from_pixel(14, 10, image::Rgb([5, 6, 7]));
    previews
        .open()?
        .store_unchecked(&path, &new_stamp, &fresh_thumb)?;
    tx.invalidate_rewritten(path.clone(), Some(new_stamp));
    tx.send(render_job(1, &path, false))?;
    match rx.recv_timeout(Duration::from_secs(5))? {
        EditResult::Ready(PhotoId(1), 1, image) => assert_eq!(image.dimensions(), (22, 16)),
        other => panic!(
            "expected cached live-stamp row after invalidate_rewritten, got {}",
            describe(&other)
        ),
    }
    assert_eq!(tx.take_invalidated(), vec![(path.clone(), false)]);
    assert!(
        previews.open()?.load_cached(&path)?.is_some(),
        "live-stamp thumbnail written after Edit In must be spared"
    );

    // Explicit `invalidate_file` purges unconditionally and notifies post-purge
    // with `renew_thumb = false`.
    tx.invalidate_file(path.clone());
    tx.send(render_job(1, &path, false))?;
    match rx.recv_timeout(Duration::from_secs(5))? {
        EditResult::Ready(PhotoId(1), 1, image) => assert_eq!(image.dimensions(), (22, 16)),
        other => panic!(
            "expected render after invalidate_file, got {}",
            describe(&other)
        ),
    }
    assert_eq!(tx.take_invalidated(), vec![(path.clone(), false)]);

    // Queued invalidations drain before shutdown when `close()` is called.
    tx.invalidate_file(path.clone());
    tx.close();
    thread.join().unwrap();
    assert!(
        previews
            .open()?
            .load_tagged_cached(&path, &source.preview_tag(plain_of(source)))?
            .is_none(),
        "queued invalidation should complete before worker exits"
    );
    Ok(())
}

#[test]
fn invalidate_reopens_missing_cache_connection_and_flushes_touches_on_idle() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("previews.sqlite3");
    let previews = Previews::new(db);
    let path = edited_png(dir.path(), "photo.png")?;
    let stamp = Stamp::read(&path)?;
    {
        let mut cache = previews.open()?;
        let im = image::RgbImage::new(8, 8);
        cache.store(&path, &stamp, &im)?;
    }
    let shared = Arc::<Shared>::default();
    let (mut renders, _rx) = counting(&shared, None, Wanted::default());
    renders.previews = previews.clone();
    // Even if `renders.cache` started as `None`, `invalidate` reopens it and
    // purges the stale row.
    renders.invalidate(Invalidation {
        path: path.clone(),
        keep_stamp: None,
        notify: Notify::OnPurge,
        renew_thumb: false,
        attempts: 0,
    });
    assert!(
        previews.open()?.load_cached(&path)?.is_none(),
        "invalidate should reopen missing cache connection and purge"
    );

    // After a cache hit sets `dirty_touches`, `next_step` yields
    // `Step::FlushTouches` before blocking idle.
    shared.lock().dirty_touches = true;
    assert!(matches!(
        step(&shared, &Wanted::default(), 1, local_only),
        Step::FlushTouches
    ));
    assert!(!shared.lock().dirty_touches);

    // Deterministic drain-on-close: even when `closed` is already set,
    // `next_step` drains queued invalidations before returning `Step::Exit`.
    shared.lock().invalidations.push_back(Invalidation {
        path,
        keep_stamp: None,
        notify: Notify::OnPurge,
        renew_thumb: false,
        attempts: 0,
    });
    shared.close();
    assert!(matches!(
        step(&shared, &Wanted::default(), 1, local_only),
        Step::Invalidate(_)
    ));
    assert!(matches!(
        step(&shared, &Wanted::default(), 1, local_only),
        Step::Exit
    ));
    Ok(())
}

#[test]
fn invalidation_retries_supersede_older_stamp_and_notify_on_terminal_failure() -> anyhow::Result<()>
{
    let dir = tempfile::tempdir()?;
    let path = edited_png(dir.path(), "photo.png")?;
    let stamp_a = Stamp {
        size: 10,
        modified_ns: 1,
    };
    let stamp_b = Stamp {
        size: 20,
        modified_ns: 2,
    };

    // Enqueueing a newer invalidation for the same path supersedes the older
    // one while preserving `Notify::Always`, `renew_thumb`, and unconditional
    // (`keep_stamp: None`) purges.
    let (queue, _sent) = EditQueue::detached();
    queue.validate_stamp(path.clone(), stamp_a);
    queue.invalidate_rewritten(path.clone(), Some(stamp_b));
    {
        let state = queue.0.lock();
        assert_eq!(state.invalidations.len(), 1);
        let inv = &state.invalidations[0];
        assert_eq!(inv.keep_stamp, Some(stamp_b));
        assert_eq!(inv.notify, Notify::Always);
        assert!(inv.renew_thumb);
    }
    let (queue_none, _sent) = EditQueue::detached();
    queue_none.invalidate_rewritten(path.clone(), None);
    queue_none.validate_stamp(path.clone(), stamp_a);
    {
        let state = queue_none.0.lock();
        assert_eq!(state.invalidations.len(), 1);
        let inv = &state.invalidations[0];
        assert_eq!(inv.keep_stamp, None);
        assert_eq!(inv.notify, Notify::Always);
        assert!(inv.renew_thumb);
    }

    // A failing retry for stamp A does not get queued behind a newer stamp B
    // that arrived while A was running; B supersedes it. A failing
    // unconditional (`keep_stamp: None`) retry preserves `None` when folded
    // into a newer `Some(stamp)` entry.
    let bad_db = dir.path().join("not-a-preview-cache.sqlite3");
    {
        let conn = rusqlite::Connection::open(&bad_db)?;
        conn.execute("CREATE TABLE other(x INTEGER)", [])?;
    }
    let shared = Arc::<Shared>::default();
    let (mut renders, rx) = counting(&shared, None, Wanted::default());
    renders.previews = Previews::new(bad_db);
    shared.lock().invalidations.push_back(Invalidation {
        path: path.clone(),
        keep_stamp: Some(stamp_b),
        notify: Notify::OnPurge,
        renew_thumb: false,
        attempts: 0,
    });
    renders.invalidate(Invalidation {
        path: path.clone(),
        keep_stamp: Some(stamp_a),
        notify: Notify::Always,
        renew_thumb: true,
        attempts: 0,
    });
    {
        let state = shared.lock();
        assert_eq!(state.invalidations.len(), 1);
        assert_eq!(state.invalidations[0].keep_stamp, Some(stamp_b));
        assert_eq!(state.invalidations[0].notify, Notify::Always);
        assert!(state.invalidations[0].renew_thumb);
    }
    renders.invalidate(Invalidation {
        path: path.clone(),
        keep_stamp: None,
        notify: Notify::OnPurge,
        renew_thumb: false,
        attempts: 0,
    });
    {
        let state = shared.lock();
        assert_eq!(state.invalidations.len(), 1);
        assert_eq!(state.invalidations[0].keep_stamp, None);
        assert_eq!(state.invalidations[0].notify, Notify::Always);
        assert!(state.invalidations[0].renew_thumb);
    }

    // Driving an unopenable cache through all `MAX_INVALIDATE_ATTEMPTS` emits
    // one `CacheError` and still delivers the `Notify::Always` UI wake.
    for _ in 0..MAX_INVALIDATE_ATTEMPTS {
        let inv = shared.lock().invalidations.pop_front().expect("queued");
        renders.invalidate(inv);
    }
    assert!(shared.lock().invalidations.is_empty());
    assert!(matches!(rx.try_recv(), Ok(EditResult::CacheError(_))));
    assert_eq!(
        std::mem::take(&mut shared.lock().invalidated),
        vec![(path, true)]
    );
    Ok(())
}
