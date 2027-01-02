use super::*;
use rawmakase_cancel::Cancel;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc;

/// The key of the file at `path` as it is now, run on `provider` in `cache`.
#[cfg(test)]
fn key_at(cache: &AiCache, path: &Path, provider: Provider) -> Result<String> {
    Ok(key(cache, &crate::storage::Identity::read(path)?, provider))
}

#[cfg(test)]
/// A cache keyed as every cache in these tests is, by the build "test": what
/// a key is computed in.
fn testing() -> AiCache {
    AiCache::new(PathBuf::new(), 0, "test")
}

/// How the stand-in model behaves.
#[derive(Default)]
pub struct Behaviour {
    /// Tiles run, across all loads.
    pub runs: AtomicUsize,
    /// Loads, per provider.
    pub loads: Mutex<Vec<Provider>>,
    /// A non-finite value from this run on, on a provider other than the CPU.
    gpu_poison_after: Option<usize>,
    /// Only this provider's runs are poisoned by `gpu_poison_after`, when set.
    poisoned: Option<Provider>,
    /// The Neural Engine's model does not load.
    neural_engine_load_fails: bool,
    /// The model does not load on CoreML's GPU.
    gpu_load_fails: bool,
    /// The Neural Engine's model does not load the first time.
    neural_engine_load_fails_once: AtomicBool,
    /// Core ML fails each prediction on the Neural Engine.
    neural_engine_run_fails: bool,
    /// Panic on the first run.
    panic: bool,
    /// Never return from a run, whatever the cancel flag says.
    hang: bool,
    /// Held before each run.
    pub gate: Mutex<()>,
    /// Panic when a loaded model is dropped, outside any job.
    panic_on_drop: bool,
    /// Held while a loaded model is dropped, which raises `dropping` first.
    drop_gate: Mutex<()>,
    dropping: AtomicBool,
}

/// Nearest-neighbour stand-in for the network, at the model's own scale (×10⁶).
struct Fake {
    provider: Provider,
    behaviour: Arc<Behaviour>,
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.behaviour.dropping.store(true, Ordering::SeqCst);
        let _gate = self.behaviour.drop_gate.lock();
        if self.behaviour.panic_on_drop && !std::thread::panicking() {
            panic!("fake model panicked when dropped");
        }
    }
}

impl TileModel for Fake {
    fn run(&mut self, input: &[f32], cancel: Cancel<'_>) -> Result<Vec<f32>, InferenceError> {
        let _gate = self.behaviour.gate.lock().unwrap();
        if cancel.is_cancelled() {
            return Err(InferenceError::Cancelled);
        }
        let n = self.behaviour.runs.fetch_add(1, Ordering::SeqCst) + 1;
        if self.provider == Provider::NeuralEngine && self.behaviour.neural_engine_run_fails {
            return Err(InferenceError::Failed("E5RT: evaluation failed".into()));
        }
        if self.behaviour.panic {
            panic!("fake model panicked");
        }
        if self.behaviour.hang {
            loop {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        let s = RAWNIND.tile;
        let o = 2 * s;
        let mut out = vec![0.; 3 * o * o];
        for y in 0..s {
            for x in 0..s {
                let p = |c: usize| input[(c * s + y) * s + x];
                let rgb = [p(0), (p(1) + p(2)) / 2., p(3)];
                for (c, v) in rgb.into_iter().enumerate() {
                    for (dy, dx) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                        out[(c * o + 2 * y + dy) * o + 2 * x + dx] = v * 1e6;
                    }
                }
            }
        }
        if self.provider != Provider::Cpu
            && self.behaviour.poisoned.is_none_or(|p| p == self.provider)
            && self
                .behaviour
                .gpu_poison_after
                .is_some_and(|after| n > after)
        {
            out[5] = f32::INFINITY;
        }
        Ok(out)
    }
}

pub struct Fixture {
    pub service: Service,
    pub behaviour: Arc<Behaviour>,
    pub dir: tempfile::TempDir,
}

pub const W: usize = 1000;

pub const H: usize = 300;

pub fn mosaic() -> Vec<f32> {
    (0..W * H)
        .map(|i| 0.1 + 0.6 * ((i * 7919) % 997) as f32 / 997.)
        .collect()
}

pub fn fixture(provider: Provider, behaviour: Behaviour) -> Fixture {
    named_fixture(provider, behaviour, converted_model)
}

/// [`fixture`] whose stand-in loader names its model on each provider with `name`.
pub fn named_fixture(
    provider: Provider,
    behaviour: Behaviour,
    name: fn(Provider) -> Option<String>,
) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let behaviour = Arc::new(behaviour);
    let source: Source = Arc::new(|path: &Path, _: Cancel<'_>| {
        anyhow::ensure!(path.exists(), "no such photo");
        if std::fs::read(path)?.starts_with(b"xtrans") {
            return Err(anyhow::Error::new(Unsupported("not Bayer")));
        }
        Ok(PackedBayer::pack(W, H, &mosaic(), [0, 0]))
    });
    let b = behaviour.clone();
    let load = move |_: &Path, provider: Provider| {
        b.loads.lock().unwrap().push(provider);
        if provider == Provider::NeuralEngine
            && b.neural_engine_load_fails_once
                .swap(false, Ordering::SeqCst)
        {
            return Err(InferenceError::Failed(
                "the Neural Engine's model would not compile this time".into(),
            ));
        }
        if provider == Provider::NeuralEngine && b.neural_engine_load_fails {
            // Held at the gate, as a slow first compile is.
            let _gate = b.gate.lock().unwrap();
            return Err(InferenceError::Failed(
                "the Neural Engine's model would not compile".into(),
            ));
        }
        if matches!(provider, Provider::CoreML | Provider::WebGpu) && b.gpu_load_fails {
            return Err(InferenceError::Failed(
                "the GPU's model would not load".into(),
            ));
        }
        Ok(Box::new(Fake {
            provider,
            behaviour: b.clone(),
        }) as Box<dyn TileModel + Send>)
    };
    let loader = Loader::new(load, name);
    let service = Service::with(
        AiCache::new(dir.path().join("cache"), 1 << 30, "test"),
        provider,
        source,
        loader,
    );
    let model = dir.path().join("model");
    std::fs::create_dir(&model).unwrap();
    std::fs::write(model.join(RAWNIND.model.name), b"m").unwrap();
    service.set_model(Some(model));
    Fixture {
        service,
        behaviour,
        dir,
    }
}

impl Fixture {
    pub fn photo(&self, name: &str) -> PathBuf {
        let path = self.dir.path().join(name);
        if !path.exists() {
            std::fs::write(&path, name.as_bytes()).unwrap();
        }
        path
    }
    pub fn plain(&self) -> Arc<CameraImage> {
        let metadata = crate::camera_data::Metadata {
            wb: [2., 1., 1.5],
            ..Default::default()
        };
        Arc::new(CameraImage {
            recovered: Default::default(),
            width: W as u32,
            height: H as u32,
            pixels: vec![[0.2; 3]; W * H].into(),
            metadata,
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        })
    }
    /// A Develop request whose updates arrive on the returned channel.
    pub fn request(
        &self,
        path: &Path,
        plain: &Arc<CameraImage>,
        region: Option<[u32; 4]>,
    ) -> (mpsc::Receiver<State>, Arc<AtomicBool>) {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let wanted = Arc::new(AtomicBool::new(true));
        self.service.request(Request {
            path: path.to_path_buf(),
            file: crate::storage::Identity::read(path).unwrap(),
            plain: plain.clone(),
            region,
            wanted: wanted.clone(),
            sink: Arc::new(move |u: Update| {
                let _ = tx.lock().unwrap().send(u.state);
            }),
        });
        (rx, wanted)
    }
}

/// An export's request for `photo`, as decoded now.
#[cfg(test)]
fn export(
    service: &Service,
    photo: &Path,
    plain: &Arc<CameraImage>,
    cancel: Cancel<'_>,
) -> Result<Arc<CameraImage>> {
    service.get(
        photo,
        &crate::storage::Identity::read(photo)?,
        plain,
        cancel,
    )
}

/// The states until the first final one.
#[cfg(test)]
fn until_final(rx: &mpsc::Receiver<State>) -> Vec<State> {
    let mut states = Vec::new();
    loop {
        let state = rx.recv_timeout(Duration::from_secs(20)).expect("an update");
        let last = matches!(state, State::Ready(_) | State::Failed(_));
        states.push(state);
        if last {
            return states;
        }
    }
}

pub fn tiles() -> usize {
    Grid::new(W.div_ceil(2), H.div_ceil(2)).tiles().len()
}

#[test]
fn develop_gets_a_partial_then_the_final_result_and_the_cache_serves_it_next() {
    let f = fixture(Provider::Cpu, Behaviour::default());
    let photo = f.photo("a.raw");
    let plain = f.plain();
    assert!(tiles() >= 2);
    // The 100% view at the right edge: its tile runs first, then one partial result.
    let (rx, _wanted) = f.request(&photo, &plain, Some([900, 100, 50, 50]));
    let states = until_final(&rx);
    let partial: Vec<_> = states
        .iter()
        .filter_map(|s| match s {
            State::Partial(p) => Some(p.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(partial.len(), 1, "{states:?}");
    let State::Ready(ready) = states.last().unwrap() else {
        panic!("{states:?}");
    };
    // A new source each time, so render caches keyed by it see the change.
    assert!(partial[0] != *ready);
    // Not computed yet in the partial: the plain image (white balanced 0.2) at the left.
    let p = &partial[0].image().pixels;
    assert_eq!(p[10], [0.2; 3]);
    // Computed: the model's output at the mosaic's scale, white balanced.
    let r = &ready.image().pixels;
    let m = mosaic();
    assert!(
        (r[10][0] - m[10] * 2.).abs() < 1e-3,
        "{:?} {}",
        r[10],
        m[10]
    );
    assert_eq!(f.behaviour.runs.load(Ordering::SeqCst), tiles());
    // Asked again: from the cache, no model run.
    let (rx, _wanted) = f.request(&photo, &plain, None);
    let states = until_final(&rx);
    assert!(matches!(states.last(), Some(State::Ready(_))), "{states:?}");
    assert_eq!(f.behaviour.runs.load(Ordering::SeqCst), tiles());
}

#[test]
fn concurrent_requests_for_one_photo_run_one_job() {
    let f = fixture(Provider::Cpu, Behaviour::default());
    let photo = f.photo("a.raw");
    let plain = f.plain();
    let gate = f.behaviour.gate.lock().unwrap();
    let (rx, _wanted) = f.request(&photo, &plain, None);
    let exports: Vec<_> = (0..2)
        .map(|_| {
            let (service, photo, plain) = (f.service.clone(), photo.clone(), plain.clone());
            std::thread::spawn(move || export(&service, &photo, &plain, Cancel::NEVER))
        })
        .collect();
    std::thread::sleep(Duration::from_millis(100));
    drop(gate);
    for export in exports {
        let image = export.join().unwrap().unwrap();
        assert_eq!(image.width, W as u32);
    }
    assert!(matches!(until_final(&rx).last(), Some(State::Ready(_))));
    assert_eq!(f.behaviour.runs.load(Ordering::SeqCst), tiles());
}

#[test]
fn a_gpu_failure_after_good_tiles_reruns_on_the_cpu_under_the_cpus_key() {
    let f = fixture(
        Provider::CoreML,
        Behaviour {
            gpu_poison_after: Some(1),
            ..Default::default()
        },
    );
    let photo = f.photo("a.raw");
    let plain = f.plain();
    let (rx, _wanted) = f.request(&photo, &plain, None);
    let export = {
        let (service, photo, plain) = (f.service.clone(), photo.clone(), plain.clone());
        std::thread::spawn(move || export(&service, &photo, &plain, Cancel::NEVER))
    };
    assert!(matches!(until_final(&rx).last(), Some(State::Ready(_))));
    export.join().unwrap().unwrap();
    assert_eq!(
        *f.behaviour.loads.lock().unwrap(),
        [Provider::CoreML, Provider::Cpu]
    );
    // The cached result is the CPU's, and a later request hits it without the GPU.
    assert!(
        f.service
            .cache()
            .contains(&key_at(&testing(), &photo, Provider::Cpu).unwrap())
    );
    assert!(
        !f.service
            .cache()
            .contains(&key_at(&testing(), &photo, Provider::CoreML).unwrap())
    );
    let runs = f.behaviour.runs.load(Ordering::SeqCst);
    let (rx, _wanted) = f.request(&photo, &plain, None);
    assert!(matches!(until_final(&rx).last(), Some(State::Ready(_))));
    assert_eq!(f.behaviour.runs.load(Ordering::SeqCst), runs);
}

/// The app asks for WebGPU where its plugin is beside the runtime, keeps such results at
/// startup and finds them again.
#[test]
fn an_installed_webgpu_plugin_is_used_and_its_results_kept() {
    if cfg!(target_vendor = "apple") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let runtime = dir.path().join("libonnxruntime.so");
    let service = Service::new(testing(), vec![runtime.clone()]);
    assert_eq!(service.shared.provider, Provider::Cpu);
    for plugin in [
        "libonnxruntime_providers_webgpu.so",
        "onnxruntime_providers_webgpu.dll",
    ] {
        std::fs::write(dir.path().join(plugin), b"").unwrap();
    }
    let service = Service::new(testing(), vec![runtime]);
    assert_eq!(service.shared.provider, Provider::WebGpu);
    assert!(providers_here().contains(&Provider::WebGpu));
}

/// WebGPU's plugin is the user's own: where it doesn't load, finds no GPU or returns
/// a value that isn't finite, the CPU gives the result and WebGPU isn't tried again.
#[test]
fn webgpu_that_fails_gives_way_to_the_cpu() {
    for behaviour in [
        Behaviour {
            gpu_load_fails: true,
            ..Default::default()
        },
        Behaviour {
            gpu_poison_after: Some(1),
            ..Default::default()
        },
    ] {
        let f = fixture(Provider::WebGpu, behaviour);
        for name in ["a.raw", "b.raw"] {
            let photo = f.photo(name);
            export(&f.service, &photo, &f.plain(), Cancel::NEVER).unwrap();
            assert!(
                f.service
                    .cache()
                    .contains(&key_at(&testing(), &photo, Provider::Cpu).unwrap())
            );
        }
        let loads = f.behaviour.loads.lock().unwrap();
        assert_eq!(loads[..2], [Provider::WebGpu, Provider::Cpu]);
        assert!(!loads[2..].contains(&Provider::WebGpu));
    }
}

/// An export alone on a GPU job that fails follows it to the CPU: the moved job
/// runs for it though no export waits on the CPU's key yet.
#[test]
fn an_export_follows_its_job_to_the_cpu() {
    let f = fixture(
        Provider::CoreML,
        Behaviour {
            gpu_poison_after: Some(1),
            ..Default::default()
        },
    );
    let photo = f.photo("a.raw");
    export(&f.service, &photo, &f.plain(), Cancel::NEVER).unwrap();
    assert_eq!(
        *f.behaviour.loads.lock().unwrap(),
        [Provider::CoreML, Provider::Cpu]
    );
    assert!(
        f.service
            .cache()
            .contains(&key_at(&testing(), &photo, Provider::Cpu).unwrap())
    );
}

/// An export waiting on a queued GPU job, which another job's GPU failure moves to
/// the CPU, still gets its result (kept for it, or queued again when it follows:
/// [`exported_counts_waiters_on_a_key_moved_here`] tells the two apart).
#[test]
fn an_export_on_a_queued_job_moved_to_the_cpu_gets_its_result() {
    let f = fixture(
        Provider::CoreML,
        Behaviour {
            gpu_poison_after: Some(1),
            ..Default::default()
        },
    );
    let plain = f.plain();
    let gate = f.behaviour.gate.lock().unwrap();
    let (first, _a) = f.request(&f.photo("a.raw"), &plain, None);
    std::thread::sleep(Duration::from_millis(50));
    let b = f.photo("b.raw");
    let export = {
        let (service, photo, plain) = (f.service.clone(), b.clone(), plain);
        std::thread::spawn(move || export(&service, &photo, &plain, Cancel::NEVER))
    };
    std::thread::sleep(Duration::from_millis(100));
    drop(gate);
    assert!(matches!(until_final(&first).last(), Some(State::Ready(_))));
    export.join().unwrap().unwrap();
    assert!(
        f.service
            .cache()
            .contains(&key_at(&testing(), &b, Provider::Cpu).unwrap())
    );
    assert!(
        !f.service
            .cache()
            .contains(&key_at(&testing(), &b, Provider::CoreML).unwrap())
    );
}

/// A job runs for an export waiting on its key, or on a key moved to it whose
/// waiter has not followed yet; once every export has left, for none.
#[test]
fn exported_counts_waiters_on_a_key_moved_here() {
    let (gpu, cpu) = ("b-gpu".to_string(), "b-cpu".to_string());
    let mut waiting = HashMap::from([(gpu.clone(), 1)]);
    let outcomes = HashMap::from([(gpu.clone(), Outcome::Moved(cpu.clone(), Provider::Cpu))]);
    assert!(exported(&waiting, &outcomes, &cpu));
    assert!(!exported(&waiting, &HashMap::new(), &cpu));
    waiting.insert(gpu, 0);
    assert!(!exported(&waiting, &outcomes, &cpu));
    waiting.insert(cpu.clone(), 1);
    assert!(exported(&waiting, &outcomes, &cpu));
}

/// A job moved twice before its export's waiter followed (the Neural Engine's, retried
/// on the GPU, then the GPU's on the CPU) still runs for it.
#[test]
fn exported_follows_a_key_moved_twice() {
    let (ane, gpu, cpu) = (
        "b-ane".to_string(),
        "b-gpu".to_string(),
        "b-cpu".to_string(),
    );
    let waiting = HashMap::from([(ane.clone(), 1)]);
    let outcomes = HashMap::from([
        (ane, Outcome::Moved(gpu.clone(), Provider::CoreML)),
        (gpu.clone(), Outcome::Moved(cpu.clone(), Provider::Cpu)),
    ]);
    assert!(exported(&waiting, &outcomes, &cpu));
    assert!(exported(&waiting, &outcomes, &gpu));
    assert!(!exported(&waiting, &outcomes, "c-cpu"));
}

#[test]
fn failures_and_panics_are_reported_and_the_worker_carries_on() {
    let f = fixture(
        Provider::Cpu,
        Behaviour {
            panic: true,
            ..Default::default()
        },
    );
    let plain = f.plain();
    let (rx, _wanted) = f.request(&f.photo("a.raw"), &plain, None);
    let states = until_final(&rx);
    assert!(
        matches!(states.last(), Some(State::Failed(why)) if why.contains("unexpectedly")),
        "{states:?}"
    );
    // An unsupported sensor says why; an export of it fails with that reason.
    let xtrans = f.photo("xtrans.raf");
    let (rx, _wanted) = f.request(&xtrans, &plain, None);
    assert!(matches!(until_final(&rx).last(), Some(State::Failed(why)) if why == "not Bayer"));
    let error = f
        .service
        .get(
            &xtrans,
            &crate::storage::Identity::read(&xtrans).unwrap(),
            &plain,
            Cancel::NEVER,
        )
        .err()
        .unwrap();
    assert_eq!(error.to_string(), "not Bayer");
    // No model: the reason, before anything runs.
    f.service.set_model(None);
    let (rx, _wanted) = f.request(&f.photo("b.raw"), &plain, None);
    assert!(
        matches!(until_final(&rx).last(), Some(State::Failed(why)) if why.contains("not installed"))
    );
}

#[test]
fn a_queued_request_no_longer_wanted_is_dropped() {
    let f = fixture(Provider::Cpu, Behaviour::default());
    let plain = f.plain();
    let gate = f.behaviour.gate.lock().unwrap();
    let (first, _a) = f.request(&f.photo("a.raw"), &plain, None);
    std::thread::sleep(Duration::from_millis(50));
    let (second, wanted) = f.request(&f.photo("b.raw"), &plain, None);
    assert!(matches!(
        second.recv_timeout(Duration::from_secs(5)),
        Ok(State::Queued)
    ));
    wanted.store(false, Ordering::Relaxed);
    drop(gate);
    assert!(matches!(until_final(&first).last(), Some(State::Ready(_))));
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(f.behaviour.runs.load(Ordering::SeqCst), tiles());
    assert!(second.try_recv().is_err());
}

#[test]
fn a_result_is_rejected_when_the_file_or_the_model_changes_during_the_run() {
    let f = fixture(Provider::Cpu, Behaviour::default());
    let photo = f.photo("a.raw");
    let plain = f.plain();
    let gate = f.behaviour.gate.lock().unwrap();
    let (rx, _wanted) = f.request(&photo, &plain, None);
    std::thread::sleep(Duration::from_millis(100));
    std::fs::write(&photo, b"replaced with another photo").unwrap();
    drop(gate);
    let states = until_final(&rx);
    assert!(
        matches!(states.last(), Some(State::Failed(why)) if why.contains("changed")),
        "{states:?}"
    );
    assert_eq!(
        std::fs::read_dir(f.dir.path().join("cache")).map_or(0, |d| d.count()),
        0
    );

    let other = f.photo("b.raw");
    let gate = f.behaviour.gate.lock().unwrap();
    let (rx, _wanted) = f.request(&other, &plain, None);
    std::thread::sleep(Duration::from_millis(100));
    f.service.set_model(None);
    drop(gate);
    let states = until_final(&rx);
    assert!(
        matches!(states.last(), Some(State::Failed(why)) if why.contains("removed")),
        "{states:?}"
    );
}

#[test]
fn a_run_that_never_returns_does_not_hold_quitting_past_the_deadline() {
    let f = fixture(
        Provider::Cpu,
        Behaviour {
            hang: true,
            ..Default::default()
        },
    );
    let plain = f.plain();
    let (_rx, _wanted) = f.request(&f.photo("a.raw"), &plain, None);
    while f.behaviour.runs.load(Ordering::SeqCst) == 0 {
        std::thread::sleep(Duration::from_millis(5));
    }
    let started = std::time::Instant::now();
    let finished = f.service.stop_within(Duration::from_millis(200));
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(!finished);
    // Asked again, it still says the worker hasn't ended.
    assert!(!f.service.stop_within(Duration::from_millis(20)));
    assert!(f.service.is_stopped());
    // After stopping, an export fails at once rather than waiting.
    assert!(
        f.service
            .get(
                &f.photo("b.raw"),
                &crate::storage::Identity::read(&f.photo("b.raw")).unwrap(),
                &plain,
                Cancel::NEVER,
            )
            .is_err()
    );
}

#[test]
fn a_cancelled_export_stops_waiting() {
    let f = fixture(Provider::Cpu, Behaviour::default());
    let plain = f.plain();
    let _gate = f.behaviour.gate.lock().unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let export = {
        let (service, photo, plain, cancel) =
            (f.service.clone(), f.photo("a.raw"), plain, cancel.clone());
        std::thread::spawn(move || export(&service, &photo, &plain, Cancel::new(&cancel)))
    };
    std::thread::sleep(Duration::from_millis(100));
    cancel.store(true, Ordering::Relaxed);
    assert!(export.join().unwrap().is_err());
}

/// An export cancelled while its job waits behind another takes the job with it:
/// nobody wants that result, and it would hold the worker for a whole run.
#[test]
fn a_queued_job_whose_export_was_cancelled_is_dropped() {
    let f = fixture(Provider::Cpu, Behaviour::default());
    let plain = f.plain();
    let gate = f.behaviour.gate.lock().unwrap();
    let (first, _a) = f.request(&f.photo("a.raw"), &plain, None);
    std::thread::sleep(Duration::from_millis(50));
    let cancel = Arc::new(AtomicBool::new(false));
    let export = {
        let (service, photo, plain, cancel) =
            (f.service.clone(), f.photo("b.raw"), plain, cancel.clone());
        std::thread::spawn(move || export(&service, &photo, &plain, Cancel::new(&cancel)))
    };
    std::thread::sleep(Duration::from_millis(100));
    cancel.store(true, Ordering::Relaxed);
    assert!(export.join().unwrap().is_err());
    drop(gate);
    assert!(matches!(until_final(&first).last(), Some(State::Ready(_))));
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(f.behaviour.runs.load(Ordering::SeqCst), tiles());
}

/// Removing the model: the running job is cancelled, the worker drops its sessions,
/// and later requests fail with the reason rather than using the removed files.
#[test]
fn unloading_cancels_the_run_drops_the_model_and_refuses_later_jobs() {
    let f = fixture(Provider::Cpu, Behaviour::default());
    let plain = f.plain();
    let gate = f.behaviour.gate.lock().unwrap();
    let (rx, _wanted) = f.request(&f.photo("a.raw"), &plain, None);
    std::thread::sleep(Duration::from_millis(100));
    let service = f.service.clone();
    let unloading = std::thread::spawn(move || service.unload());
    std::thread::sleep(Duration::from_millis(50));
    drop(gate);
    unloading.join().unwrap();
    assert!(!f.service.queue().unload, "the worker dropped its models");
    // The cancelled run reported nothing as a failure; nothing was cached.
    while let Ok(state) = rx.recv_timeout(Duration::from_millis(300)) {
        assert!(!matches!(state, State::Ready(_)), "{state:?}");
    }
    let (rx, _wanted) = f.request(&f.photo("b.raw"), &plain, None);
    assert!(
        matches!(until_final(&rx).last(), Some(State::Failed(why)) if why.contains("not installed"))
    );
}

/// A file replaced while its job waited in the queue is not run: the identity the
/// request captured no longer holds, and nothing is cached under its key.
#[test]
fn a_file_replaced_while_its_job_waits_is_refused() {
    let f = fixture(Provider::Cpu, Behaviour::default());
    let plain = f.plain();
    let gate = f.behaviour.gate.lock().unwrap();
    let (first, _a) = f.request(&f.photo("a.raw"), &plain, None);
    std::thread::sleep(Duration::from_millis(50));
    let b = f.photo("b.raw");
    let original_key = key_at(&testing(), &b, Provider::Cpu).unwrap();
    let (second, _b) = f.request(&b, &plain, None);
    std::fs::write(&b, b"another photo of other length").unwrap();
    drop(gate);
    assert!(matches!(until_final(&first).last(), Some(State::Ready(_))));
    let states = until_final(&second);
    assert!(
        matches!(states.last(), Some(State::Failed(why)) if why.contains("changed")),
        "{states:?}"
    );
    assert!(!f.service.cache().contains(&original_key));
}

/// A request for the same photo made while the finished job is still handing out its
/// result is not lost: it gets the result too (from the cache).
#[test]
fn a_request_while_the_result_is_handed_out_still_gets_it() {
    let f = fixture(Provider::Cpu, Behaviour::default());
    let photo = f.photo("a.raw");
    let plain = f.plain();
    let (entered_tx, entered) = mpsc::channel::<()>();
    let (release_tx, release) = mpsc::channel::<()>();
    let (entered_tx, release) = (Mutex::new(entered_tx), Mutex::new(release));
    let wanted = Arc::new(AtomicBool::new(true));
    f.service.request(Request {
        path: photo.clone(),
        file: crate::storage::Identity::read(&photo).unwrap(),
        plain: plain.clone(),
        region: None,
        wanted,
        sink: Arc::new(move |u: Update| {
            if matches!(u.state, State::Ready(_)) {
                let _ = entered_tx.lock().unwrap().send(());
                let _ = release
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(10));
            }
        }),
    });
    entered
        .recv_timeout(Duration::from_secs(20))
        .expect("the first result");
    let (second, _wanted) = f.request(&photo, &plain, None);
    release_tx.send(()).unwrap();
    assert!(matches!(until_final(&second).last(), Some(State::Ready(_))));
}

/// A photo decoded from one file is never denoised from another: a request or an
/// export whose file changed since it was decoded is refused.
#[test]
fn a_file_changed_since_it_was_decoded_is_refused() {
    let f = fixture(Provider::Cpu, Behaviour::default());
    let photo = f.photo("a.raw");
    let plain = f.plain();
    let decoded = crate::storage::Identity::read(&photo).unwrap();
    std::fs::write(&photo, b"a different photo, same name").unwrap();
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    f.service.request(Request {
        path: photo.clone(),
        file: decoded.clone(),
        plain: plain.clone(),
        region: None,
        wanted: Arc::new(AtomicBool::new(true)),
        sink: Arc::new(move |u: Update| {
            let _ = tx.lock().unwrap().send(u.state);
        }),
    });
    assert!(matches!(until_final(&rx).last(), Some(State::Failed(why)) if why.contains("changed")));
    let error = f
        .service
        .get(&photo, &decoded, &plain, Cancel::NEVER)
        .err()
        .unwrap();
    assert!(error.to_string().contains("changed"), "{error}");
    assert!(error.is::<Changed>(), "{error:?}");
    assert_eq!(f.behaviour.runs.load(Ordering::SeqCst), 0);
}

/// An export is handed the run's failure of its kind, not only its text: a
/// model that isn't installed, a sensor AI Denoise doesn't read, a service
/// stopped while it waited.
#[test]
fn an_exports_failure_keeps_its_kind() {
    let f = fixture(Provider::Cpu, Behaviour::default());
    let plain = f.plain();
    let xtrans = f.photo("x.raw");
    std::fs::write(&xtrans, b"xtrans").unwrap();
    let e = export(&f.service, &xtrans, &plain, Cancel::NEVER)
        .err()
        .unwrap();
    assert_eq!(
        e.downcast_ref::<Unsupported>().map(|u| u.0),
        Some("not Bayer")
    );
    f.service.set_model(None);
    let e = export(&f.service, &f.photo("a.raw"), &plain, Cancel::NEVER)
        .err()
        .unwrap();
    assert!(e.is::<MissingModel>(), "{e:?}");
    assert_eq!(e.to_string(), "The AI Denoise model is not installed.");
    f.service.stop();
    let e = export(&f.service, &f.photo("b.raw"), &plain, Cancel::NEVER)
        .err()
        .unwrap();
    assert!(e.is::<Cancelled>(), "{e:?}");
}

/// A queued job whose file was replaced is refused even when the cache holds the
/// result of the file it was asked for.
#[test]
fn a_replaced_file_is_refused_on_a_cache_hit_too() {
    let f = fixture(Provider::Cpu, Behaviour::default());
    let plain = f.plain();
    let b = f.photo("b.raw");
    let (warm, _w) = f.request(&b, &plain, None);
    assert!(matches!(until_final(&warm).last(), Some(State::Ready(_))));
    let gate = f.behaviour.gate.lock().unwrap();
    let (first, _a) = f.request(&f.photo("a.raw"), &plain, None);
    std::thread::sleep(Duration::from_millis(50));
    let (second, _b) = f.request(&b, &plain, None);
    std::fs::write(&b, b"replaced by another photo").unwrap();
    drop(gate);
    assert!(matches!(until_final(&first).last(), Some(State::Ready(_))));
    let states = until_final(&second);
    assert!(
        matches!(states.last(), Some(State::Failed(why)) if why.contains("changed")),
        "{states:?}"
    );
}

/// After the GPU failed, jobs already queued run on the CPU under the CPU's keys.
#[test]
fn jobs_queued_when_the_gpu_fails_move_to_the_cpu() {
    let f = fixture(
        Provider::CoreML,
        Behaviour {
            gpu_poison_after: Some(1),
            ..Default::default()
        },
    );
    let plain = f.plain();
    let gate = f.behaviour.gate.lock().unwrap();
    let (first, _a) = f.request(&f.photo("a.raw"), &plain, None);
    std::thread::sleep(Duration::from_millis(50));
    let b = f.photo("b.raw");
    let (second, _b) = f.request(&b, &plain, None);
    drop(gate);
    assert!(matches!(until_final(&first).last(), Some(State::Ready(_))));
    assert!(matches!(until_final(&second).last(), Some(State::Ready(_))));
    assert!(
        f.service
            .cache()
            .contains(&key_at(&testing(), &b, Provider::Cpu).unwrap())
    );
    assert!(
        !f.service
            .cache()
            .contains(&key_at(&testing(), &b, Provider::CoreML).unwrap())
    );
}

/// Issue 808 (D3): Develop's request is keyed by the file's identity captured before
/// decoding, without reading the file on the calling thread (the UI's): a file on a
/// stalled drive must not freeze the window. The worker still checks the file.
/// Not on iOS, which has no `mkfifo` program to make the pipe with.
#[cfg(all(unix, not(target_os = "ios")))]
#[test]
fn a_request_does_not_read_the_file_on_the_calling_thread() {
    let f = fixture(Provider::Cpu, Behaviour::default());
    let photo = f.photo("a.raw");
    let file = crate::storage::Identity::read(&photo).unwrap();
    // Replaced by a pipe nobody writes to: opening it blocks, as a stalled drive does.
    std::fs::remove_file(&photo).unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(&photo)
        .status()
        .unwrap();
    assert!(made.success());
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    let (returned, returned_rx) = mpsc::channel();
    let service = f.service.clone();
    let plain = f.plain();
    let path = photo.clone();
    std::thread::spawn(move || {
        service.request(Request {
            path,
            file,
            plain,
            region: None,
            wanted: Arc::new(AtomicBool::new(true)),
            sink: Arc::new(move |u: Update| {
                let _ = tx.lock().unwrap().send(u.state);
            }),
        });
        let _ = returned.send(());
    });
    returned_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the request read the file on the calling thread");
    // The drive comes back with something else there: the worker refuses it.
    drop(
        std::fs::OpenOptions::new()
            .write(true)
            .open(&photo)
            .unwrap(),
    );
    let states = until_final(&rx);
    assert!(
        matches!(states.last(), Some(State::Failed(why)) if why.contains("changed")),
        "{states:?}"
    );
    assert_eq!(f.behaviour.runs.load(Ordering::SeqCst), 0);
}

/// Issue 808 (D3, review): a request that joins a job for the same file under another
/// path (a hard link) gets no result once its own file was replaced, though the job's
/// file is unchanged: the request is checked against its own file, by the worker.
#[cfg(unix)]
#[test]
fn a_request_joining_another_paths_job_is_refused_when_its_file_changed() {
    let f = fixture(Provider::Cpu, Behaviour::default());
    let plain = f.plain();
    let a = f.photo("a.raw");
    let b = f.dir.path().join("b.raw");
    std::fs::hard_link(&a, &b).unwrap();
    let decoded_b = crate::storage::Identity::read(&b).unwrap();
    for joins in ["running", "pending"] {
        let gate = f.behaviour.gate.lock().unwrap();
        // A job ahead holds the worker while the one asked for in Develop is pending.
        let (ahead, _x) = (joins == "pending")
            .then(|| f.request(&f.photo("x.raw"), &plain, None))
            .unzip();
        let (first, _a) = f.request(&a, &plain, None);
        std::fs::remove_file(&b).unwrap();
        std::fs::write(&b, b"another photo under the linked name").unwrap();
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        f.service.request(Request {
            path: b.clone(),
            file: decoded_b.clone(),
            plain: plain.clone(),
            region: None,
            wanted: Arc::new(AtomicBool::new(true)),
            sink: Arc::new(move |u: Update| {
                let _ = tx.lock().unwrap().send(u.state);
            }),
        });
        drop(gate);
        if let Some(ahead) = ahead {
            until_final(&ahead);
        }
        assert!(
            matches!(until_final(&first).last(), Some(State::Ready(_))),
            "{joins}"
        );
        let states = until_final(&rx);
        assert!(
            matches!(states.last(), Some(State::Failed(why)) if why.contains("changed")),
            "{joins}: {states:?}"
        );
        assert!(
            !states
                .iter()
                .any(|s| matches!(s, State::Partial(_) | State::Ready(_))),
            "{joins}: {states:?}"
        );
        // Linked again for the next round.
        std::fs::remove_file(&b).unwrap();
        std::fs::hard_link(&a, &b).unwrap();
        f.service.cache().purge();
    }
}

/// Issue 808 (D4): a sink that panics on the final result, after the job's outcome is
/// published, must not strand the job queued behind it: its export waiter and its
/// Develop request each get a final outcome, and the service is idle afterwards.
#[test]
fn a_sink_panicking_on_the_final_result_strands_no_queued_job() {
    let f = fixture(Provider::Cpu, Behaviour::default());
    let plain = f.plain();
    let gate = f.behaviour.gate.lock().unwrap();
    let a = f.photo("a.raw");
    f.service.request(Request {
        path: a.clone(),
        file: crate::storage::Identity::read(&a).unwrap(),
        plain: plain.clone(),
        region: None,
        wanted: Arc::new(AtomicBool::new(true)),
        sink: Arc::new(|u: Update| {
            if matches!(u.state, State::Ready(_) | State::Failed(_)) {
                panic!("a sink panicked on the final result");
            }
        }),
    });
    // A's job is running (held at its first tile); B's is queued behind it.
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while f.service.queue().running.is_none() {
        assert!(std::time::Instant::now() < deadline, "A's job never ran");
        std::thread::sleep(Duration::from_millis(5));
    }
    let b = f.photo("b.raw");
    let (develop, _wanted) = f.request(&b, &plain, None);
    let (exported, exported_rx) = mpsc::channel();
    let (service, waiter_plain, waiter_photo) = (f.service.clone(), plain, b);
    std::thread::spawn(move || {
        let _ =
            exported.send(export(&service, &waiter_photo, &waiter_plain, Cancel::NEVER).is_ok());
    });
    while f.service.queue().waiting.is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "the export never waited"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(gate);
    let states = until_final(&develop);
    assert!(
        matches!(states.last(), Some(State::Ready(_) | State::Failed(_))),
        "{states:?}"
    );
    exported_rx
        .recv_timeout(Duration::from_secs(20))
        .expect("the export waiting for the queued job gets an outcome");
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while f.service.busy() {
        assert!(
            std::time::Instant::now() < deadline,
            "the service stays busy"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Issue 808 (D4): when the worker thread itself dies, between jobs, the jobs queued
/// fail rather than wait for it, the service is idle, and the next request starts a
/// new worker.
#[test]
fn queued_jobs_fail_when_the_worker_dies_and_the_next_request_restarts_it() {
    let f = fixture(
        Provider::Cpu,
        Behaviour {
            panic_on_drop: true,
            ..Default::default()
        },
    );
    let plain = f.plain();
    let (first, _a) = f.request(&f.photo("a.raw"), &plain, None);
    assert!(matches!(until_final(&first).last(), Some(State::Ready(_))));
    // Queued while the worker is to drop its loaded model, whose drop panics.
    let b = f.photo("b.raw");
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    {
        let mut queue = f.service.queue();
        let identity = crate::storage::Identity::read(&b).unwrap();
        queue.pending.push_back(Job {
            key: key(&testing(), &identity, Provider::Cpu),
            provider: Provider::Cpu,
            identity,
            path: b.clone(),
            region: None,
            develop: vec![(
                plain.clone(),
                Arc::new(AtomicBool::new(true)),
                Arc::new(move |u: Update| {
                    let _ = tx.lock().unwrap().send(u.state);
                }),
            )],
            after_neural_engine: None,
        });
        queue.unload = true;
    }
    f.service.shared.changed.notify_all();
    let states = until_final(&rx);
    assert!(
        matches!(states.last(), Some(State::Failed(why)) if why.contains("unexpectedly")),
        "{states:?}"
    );
    assert!(!f.service.busy());
    // A new worker takes the next request.
    let (again, _b) = f.request(&b, &plain, None);
    assert!(matches!(until_final(&again).last(), Some(State::Ready(_))));
}

/// Issue 808 (D4, review): a request made while the dying worker is still telling the
/// jobs it failed is not left to it: it starts a new worker, which runs it.
#[test]
fn a_request_while_the_dying_worker_reports_its_failures_starts_a_new_worker() {
    let f = fixture(
        Provider::Cpu,
        Behaviour {
            panic_on_drop: true,
            ..Default::default()
        },
    );
    let plain = f.plain();
    let (first, _a) = f.request(&f.photo("a.raw"), &plain, None);
    assert!(matches!(until_final(&first).last(), Some(State::Ready(_))));
    // B's failure is reported to a sink that holds the dying worker until released.
    let (told, told_rx) = mpsc::channel();
    let told = Mutex::new(told);
    let (release, released) = mpsc::channel::<()>();
    let released = Mutex::new(released);
    let b = f.photo("b.raw");
    {
        let mut queue = f.service.queue();
        let identity = crate::storage::Identity::read(&b).unwrap();
        queue.pending.push_back(Job {
            key: key(&testing(), &identity, Provider::Cpu),
            provider: Provider::Cpu,
            identity,
            path: b,
            region: None,
            develop: vec![(
                plain.clone(),
                Arc::new(AtomicBool::new(true)),
                Arc::new(move |u: Update| {
                    if matches!(u.state, State::Failed(_)) {
                        told.lock().unwrap().send(()).unwrap();
                        let _ = released.lock().unwrap().recv();
                    }
                }),
            )],
            after_neural_engine: None,
        });
        queue.unload = true;
    }
    f.service.shared.changed.notify_all();
    told_rx
        .recv_timeout(Duration::from_secs(20))
        .expect("B's failure is told");
    let (c, _c) = f.request(&f.photo("c.raw"), &plain, None);
    release.send(()).unwrap();
    let states = until_final(&c);
    assert!(matches!(states.last(), Some(State::Ready(_))), "{states:?}");
}

/// A result is filed under the file's identity, the model and its assembly version,
/// the provider and the build, in the form the results already on disk have.
#[test]
fn a_result_key_keeps_its_form() {
    let id = crate::storage::Identity {
        size: 12,
        modified_ns: 34,
        prefix_hash: "ab".into(),
    };
    assert_eq!(
        key(&testing(), &id, Provider::CoreML),
        format!(
            "ab-12-34-{}-a{}-CoreML-{}",
            RAWNIND.model.sha256, RAWNIND.version, "test"
        )
    );
    let cache = AiCache::new(PathBuf::new(), 0, "release");
    for provider in providers_here() {
        let k = key(&cache, &id, *provider);
        assert!(is_current_cache_key(&k, "release"), "{k}");
        assert!(!is_current_cache_key(&k, "dev-1-2"), "{k}");
    }
    assert!(!is_current_cache_key(
        &format!("ab-12-34-oldsha-a{}-Cpu-release", RAWNIND.version),
        "release"
    ));
    assert!(!is_current_cache_key(
        &format!("ab-12-34-{}-a0-Cpu-release", RAWNIND.model.sha256),
        "release"
    ));
    assert!(!is_current_cache_key(
        &format!(
            "ab-12-34-{}-a{}-NeuralEngine-oldtag-release",
            RAWNIND.model.sha256, RAWNIND.version
        ),
        "release"
    ));
}

/// The Neural Engine's tests: the stand-in loader runs whatever it is asked to.
#[cfg(all(
    test,
    target_vendor = "apple",
    target_arch = "aarch64",
    not(target_abi = "sim")
))]
mod neural_engine {
    use super::*;

    /// The user's choice of the Neural Engine, as Preferences sets it.
    fn choose_neural_engine(f: &Fixture) {
        f.service.set_neural_engine(true);
    }

    #[test]
    fn unless_the_user_chose_it_the_neural_engine_leaves_the_photo_to_the_gpu() {
        let f = fixture(Provider::NeuralEngine, Behaviour::default());
        // As the app's service starts, until its preference turns it on.
        f.service.set_neural_engine(false);
        let photo = f.photo("a.raw");
        let (rx, _wanted) = f.request(&photo, &f.plain(), None);
        assert!(matches!(until_final(&rx).last(), Some(State::Ready(_))));
        assert_eq!(*f.behaviour.loads.lock().unwrap(), [Provider::CoreML]);
        assert!(
            f.service
                .cache()
                .contains(&key_at(&testing(), &photo, Provider::CoreML).unwrap())
        );
    }

    /// A loader of its own whose Neural Engine fails: the photo moves to the GPU, and
    /// its result is kept under the name the loader gives its GPU model.
    #[test]
    fn a_loader_of_its_own_moving_off_the_neural_engine_keeps_its_names() {
        fn own(provider: Provider) -> Option<String> {
            Some(format!("own-{}", provider.name()))
        }
        let f = named_fixture(
            Provider::NeuralEngine,
            Behaviour {
                neural_engine_load_fails: true,
                ..Behaviour::default()
            },
            own,
        );
        let photo = f.photo("a.raw");
        let (rx, _wanted) = f.request(&photo, &f.plain(), None);
        assert!(matches!(until_final(&rx).last(), Some(State::Ready(_))));
        let identity = crate::storage::Identity::read(&photo).unwrap();
        let cache = f.service.cache();
        assert!(cache.contains(&key_named(
            cache,
            &identity,
            Provider::CoreML,
            Some("own-CoreML")
        )));
        assert_eq!(
            f.service.finished(&identity),
            Some(key_named(
                cache,
                &identity,
                Provider::CoreML,
                Some("own-CoreML")
            ))
        );
        assert!(
            finished(cache, &identity).is_none(),
            "not the app's loader's"
        );
        // The reason as the Neural Engine gave it, not the move's own wording.
        let why = f.service.neural_engine_failure().unwrap();
        assert!(why.starts_with("its model could not be loaded"), "{why}");
        // Chosen off, nothing is given up; chosen again, it is tried again.
        f.service.set_neural_engine(false);
        assert!(f.service.neural_engine_failure().is_none());
        f.service.set_neural_engine(true);
        assert!(f.service.neural_engine_failure().is_none());
        assert!(!cache.contains(&key(cache, &identity, Provider::CoreML)));
    }

    /// Once the Neural Engine is given up, every job it would have run says why when it
    /// fails too: the one moved off it, a photo asked for in Develop after, and an export.
    #[test]
    fn every_job_the_given_up_neural_engine_would_have_run_says_why() {
        let f = fixture(
            Provider::NeuralEngine,
            Behaviour {
                neural_engine_load_fails: true,
                gpu_load_fails: true,
                ..Behaviour::default()
            },
        );
        let failed = |name: &str| {
            let photo = f.photo(name);
            let (rx, _wanted) = f.request(&photo, &f.plain(), None);
            match until_final(&rx).last() {
                Some(State::Failed(why)) => why.clone(),
                states => panic!("{states:?}"),
            }
        };
        for why in [failed("moved.raw"), failed("after.raw")] {
            assert!(why.contains("The Neural Engine was given up"), "{why}");
            assert!(why.contains("would not compile"), "{why}");
        }
        let photo = f.photo("exported.raw");
        let Err(e) = export(&f.service, &photo, &f.plain(), Cancel::NEVER) else {
            panic!("exported without a model that loads");
        };
        assert!(
            format!("{e:#}").contains("The Neural Engine was given up"),
            "{e:#}"
        );
        // Chosen off, a failure is the GPU's alone.
        f.service.set_neural_engine(false);
        assert!(!failed("off.raw").contains("Neural Engine"));
    }

    /// Naming the Neural Engine chooses it: no other call is needed for it to run there.
    #[test]
    fn a_service_on_the_neural_engine_runs_there_unasked() {
        let f = fixture(Provider::NeuralEngine, Behaviour::default());
        assert!(f.service.neural_engine());
        let photo = f.photo("a.raw");
        let (rx, _wanted) = f.request(&photo, &f.plain(), None);
        assert!(matches!(until_final(&rx).last(), Some(State::Ready(_))));
        assert_eq!(*f.behaviour.loads.lock().unwrap(), [Provider::NeuralEngine]);
    }

    #[test]
    fn chosen_the_neural_engines_result_has_its_own_key_and_the_library_finds_it() {
        let f = fixture(Provider::NeuralEngine, Behaviour::default());
        choose_neural_engine(&f);
        let photo = f.photo("a.raw");
        let (rx, _wanted) = f.request(&photo, &f.plain(), None);
        assert!(matches!(until_final(&rx).last(), Some(State::Ready(_))));
        assert_eq!(*f.behaviour.loads.lock().unwrap(), [Provider::NeuralEngine]);
        let neural = key_at(&testing(), &photo, Provider::NeuralEngine).unwrap();
        assert!(f.service.cache().contains(&neural));
        // Half precision's result never stands in for the GPU's.
        assert!(
            !f.service
                .cache()
                .contains(&key_at(&testing(), &photo, Provider::CoreML).unwrap())
        );
        let identity = crate::storage::Identity::read(&photo).unwrap();
        assert_eq!(finished(f.service.cache(), &identity), Some(neural));
    }

    #[test]
    fn a_neural_engine_model_that_wont_load_moves_the_job_and_the_next_ones_to_the_gpu() {
        let f = fixture(
            Provider::NeuralEngine,
            Behaviour {
                neural_engine_load_fails: true,
                ..Default::default()
            },
        );
        choose_neural_engine(&f);
        let photo = f.photo("a.raw");
        let plain = f.plain();
        let (rx, _wanted) = f.request(&photo, &plain, None);
        assert!(matches!(until_final(&rx).last(), Some(State::Ready(_))));
        assert!(
            f.service
                .cache()
                .contains(&key_at(&testing(), &photo, Provider::CoreML).unwrap())
        );
        // Not tried again in this session.
        let (rx, _wanted) = f.request(&f.photo("b.raw"), &plain, None);
        assert!(matches!(until_final(&rx).last(), Some(State::Ready(_))));
        assert_eq!(
            *f.behaviour.loads.lock().unwrap(),
            [Provider::NeuralEngine, Provider::CoreML]
        );
    }

    #[test]
    fn a_neural_engine_failure_after_good_tiles_reruns_on_the_gpu_not_the_cpu() {
        let f = fixture(
            Provider::NeuralEngine,
            Behaviour {
                gpu_poison_after: Some(1),
                poisoned: Some(Provider::NeuralEngine),
                ..Default::default()
            },
        );
        choose_neural_engine(&f);
        let photo = f.photo("a.raw");
        let plain = f.plain();
        let (rx, _wanted) = f.request(&photo, &plain, None);
        // An export of the same photo follows the job to the GPU.
        let export = {
            let (service, photo, plain) = (f.service.clone(), photo.clone(), plain);
            std::thread::spawn(move || export(&service, &photo, &plain, Cancel::NEVER))
        };
        assert!(matches!(until_final(&rx).last(), Some(State::Ready(_))));
        export.join().unwrap().unwrap();
        assert_eq!(
            *f.behaviour.loads.lock().unwrap(),
            [Provider::NeuralEngine, Provider::CoreML]
        );
        assert!(
            f.service
                .cache()
                .contains(&key_at(&testing(), &photo, Provider::CoreML).unwrap())
        );
        for provider in [Provider::NeuralEngine, Provider::Cpu] {
            assert!(
                !f.service
                    .cache()
                    .contains(&key_at(&testing(), &photo, provider).unwrap()),
                "{provider:?}"
            );
        }
    }

    /// An export alone on a Neural Engine job that fails follows it to the GPU, the job
    /// moved under the GPU's key and provider.
    #[test]
    fn an_export_follows_its_job_from_the_neural_engine_to_the_gpu() {
        let f = fixture(
            Provider::NeuralEngine,
            Behaviour {
                neural_engine_load_fails: true,
                ..Default::default()
            },
        );
        choose_neural_engine(&f);
        let photo = f.photo("a.raw");
        export(&f.service, &photo, &f.plain(), Cancel::NEVER).unwrap();
        assert_eq!(
            *f.behaviour.loads.lock().unwrap(),
            [Provider::NeuralEngine, Provider::CoreML]
        );
        assert!(
            f.service
                .cache()
                .contains(&key_at(&testing(), &photo, Provider::CoreML).unwrap())
        );
    }

    #[test]
    fn a_core_ml_error_on_the_neural_engine_moves_the_job_to_the_gpu() {
        let f = fixture(
            Provider::NeuralEngine,
            Behaviour {
                neural_engine_run_fails: true,
                ..Default::default()
            },
        );
        choose_neural_engine(&f);
        let photo = f.photo("a.raw");
        let (rx, _wanted) = f.request(&photo, &f.plain(), None);
        assert!(matches!(until_final(&rx).last(), Some(State::Ready(_))));
        assert_eq!(
            *f.behaviour.loads.lock().unwrap(),
            [Provider::NeuralEngine, Provider::CoreML]
        );
        assert!(
            f.service
                .cache()
                .contains(&key_at(&testing(), &photo, Provider::CoreML).unwrap())
        );
    }

    #[test]
    fn the_neural_engines_key_names_its_converted_model() {
        let f = fixture(Provider::Cpu, Behaviour::default());
        let photo = f.photo("a.raw");
        let neural = key_at(&testing(), &photo, Provider::NeuralEngine).unwrap();
        let tag = rawmakase_inference::neural_engine::tag();
        assert!(neural.contains(tag), "{neural}");
        assert!(
            !key_at(&testing(), &photo, Provider::CoreML)
                .unwrap()
                .contains(tag)
        );
    }

    /// A model removed while its first load runs fails that load; the job was cancelled,
    /// so the Neural Engine is not taken for broken and serves the next photo.
    #[test]
    fn a_load_that_fails_while_its_job_is_cancelled_leaves_the_neural_engine_on() {
        let f = fixture(
            Provider::NeuralEngine,
            Behaviour {
                neural_engine_load_fails: true,
                ..Default::default()
            },
        );
        choose_neural_engine(&f);
        let gate = f.behaviour.gate.lock().unwrap();
        let (rx, _wanted) = f.request(&f.photo("a.raw"), &f.plain(), None);
        let started = std::time::Instant::now();
        while f.behaviour.loads.lock().unwrap().is_empty() {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "the load never began"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        // The model removed meanwhile: the running job is cancelled, then its load fails.
        let unload = {
            let service = f.service.clone();
            std::thread::spawn(move || service.unload())
        };
        std::thread::sleep(Duration::from_millis(100));
        drop(gate);
        unload.join().unwrap();
        let started = std::time::Instant::now();
        while f.service.busy() {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "the job never ended"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        // A cancelled job's failure is nobody's to hear.
        assert!(!matches!(rx.try_recv(), Ok(State::Ready(_))));
        assert!(f.service.queue().neural_engine_failed.is_none());
        assert_eq!(*f.behaviour.loads.lock().unwrap(), [Provider::NeuralEngine]);
        // Installed again, the next photo goes to the Neural Engine.
        f.service.set_model(Some(f.dir.path().join("model")));
        let photo = f.photo("b.raw");
        let identity = crate::storage::Identity::read(&photo).unwrap();
        let (keyed, _queue) = f.service.keyed(identity).unwrap();
        assert_eq!(keyed.provider, Provider::NeuralEngine);
    }

    /// Turning the Neural Engine on again tries it again after it failed; off, new
    /// requests go to the GPU.
    #[test]
    fn the_users_choice_decides_new_requests_and_turning_it_on_retries_a_failed_engine() {
        let f = fixture(
            Provider::NeuralEngine,
            Behaviour {
                neural_engine_load_fails: true,
                ..Default::default()
            },
        );
        choose_neural_engine(&f);
        let (rx, _wanted) = f.request(&f.photo("a.raw"), &f.plain(), None);
        assert!(matches!(until_final(&rx).last(), Some(State::Ready(_))));
        assert!(f.service.queue().neural_engine_failed.is_some());
        let provider = |f: &Fixture| {
            let identity = crate::storage::Identity::read(&f.photo("b.raw")).unwrap();
            f.service.keyed(identity).unwrap().0.provider
        };
        assert_eq!(provider(&f), Provider::CoreML);
        f.service.set_neural_engine(false);
        assert_eq!(provider(&f), Provider::CoreML);
        f.service.set_neural_engine(true);
        assert!(f.service.queue().neural_engine_failed.is_none());
        assert_eq!(provider(&f), Provider::NeuralEngine);
    }

    /// An export of a photo whose earlier job fell back to the GPU runs on the Neural
    /// Engine once it is turned on again, not on the GPU the earlier job moved to.
    #[test]
    fn an_export_after_the_neural_engine_is_turned_on_again_runs_there() {
        let f = fixture(
            Provider::NeuralEngine,
            Behaviour {
                neural_engine_load_fails_once: AtomicBool::new(true),
                ..Default::default()
            },
        );
        choose_neural_engine(&f);
        let photo = f.photo("a.raw");
        let plain = f.plain();
        let (rx, _wanted) = f.request(&photo, &plain, None);
        assert!(matches!(until_final(&rx).last(), Some(State::Ready(_))));
        assert!(
            f.service
                .cache()
                .contains(&key_at(&testing(), &photo, Provider::CoreML).unwrap())
        );
        f.service.set_neural_engine(false);
        f.service.set_neural_engine(true);
        export(&f.service, &photo, &plain, Cancel::NEVER).unwrap();
        assert!(
            f.service
                .cache()
                .contains(&key_at(&testing(), &photo, Provider::NeuralEngine).unwrap())
        );
        assert_eq!(
            *f.behaviour.loads.lock().unwrap(),
            [
                Provider::NeuralEngine,
                Provider::CoreML,
                Provider::NeuralEngine
            ]
        );
    }
}

/// Issue 808 (D5): the renders of one `render-batch` share one service, so the model
/// loads once rather than for each job.
#[test]
fn one_services_renders_load_the_model_once() {
    let f = fixture(Provider::Cpu, Behaviour::default());
    let plain = f.plain();
    for name in ["a.raw", "b.raw"] {
        let photo = f.photo(name);
        export(&f.service, &photo, &plain, Cancel::NEVER).unwrap();
    }
    assert_eq!(*f.behaviour.loads.lock().unwrap(), vec![Provider::Cpu]);
    assert!(f.service.stop_within(Duration::from_secs(3)));
    assert!(!f.service.busy());
}

/// Two callers stopping the service at once, each with its deadline, are
/// both told the truth: a worker still in its run hasn't ended, whichever
/// of them got to the stop first.
#[test]
fn overlapping_stops_both_see_a_worker_still_running() {
    let f = fixture(
        Provider::Cpu,
        Behaviour {
            hang: true,
            ..Default::default()
        },
    );
    let plain = f.plain();
    let (_rx, _wanted) = f.request(&f.photo("a.raw"), &plain, None);
    while f.behaviour.runs.load(Ordering::SeqCst) == 0 {
        std::thread::sleep(Duration::from_millis(5));
    }
    let (a, b) = (f.service.clone(), f.service);
    let first = std::thread::spawn(move || a.stop_within(Duration::from_millis(300)));
    std::thread::sleep(Duration::from_millis(50));
    let second = std::thread::spawn(move || b.stop_within(Duration::from_millis(100)));
    assert!(
        !second.join().unwrap(),
        "the second stop, during the first's wait"
    );
    assert!(!first.join().unwrap(), "the first stop");
}

/// A photo opened as a rendered file is refused at once, whatever its file holds
/// (a RAW saved as a TIFF, which the desktop opens as its thumbnail): Develop hears
/// why, an export fails, the model never runs and nothing is stored. The same file
/// opened as a RAW runs.
#[test]
fn a_photo_opened_as_a_rendered_file_is_refused_before_anything_runs() {
    let f = fixture(Provider::Cpu, Behaviour::default());
    let photo = f.photo("scan.tif");
    let raw = f.plain();
    let mut rendered = (*raw).clone();
    rendered.metadata.source = crate::camera_data::Source::Rendered;
    let rendered = Arc::new(rendered);
    let (rx, _wanted) = f.request(&photo, &rendered, None);
    match until_final(&rx).as_slice() {
        [State::Failed(why)] => assert_eq!(why, RAW_ONLY),
        states => panic!("{states:?}"),
    }
    let Err(e) = export(&f.service, &photo, &rendered, Cancel::NEVER) else {
        panic!("a rendered photo exported with AI Denoise");
    };
    assert_eq!(e.to_string(), RAW_ONLY);
    assert_eq!(f.behaviour.runs.load(Ordering::SeqCst), 0);
    let key = key_at(f.service.cache(), &photo, Provider::Cpu).unwrap();
    assert!(!f.service.cache().contains(&key));
    export(&f.service, &photo, &raw, Cancel::NEVER).unwrap();
    assert_eq!(f.behaviour.runs.load(Ordering::SeqCst), tiles());
}

/// The app's service leaves the Neural Engine to the user's choice; a service that
/// names it has chosen it, and one that names another provider has not.
#[test]
fn naming_the_neural_engine_chooses_it_and_the_apps_service_waits_for_the_user() {
    let cache = || AiCache::new(tempfile::tempdir().unwrap().keep(), 1 << 20, "test");
    assert!(!Service::new(cache(), Vec::new()).neural_engine());
    assert!(Service::on(cache(), Provider::NeuralEngine, Vec::new()).neural_engine());
    assert!(!Service::on(cache(), Provider::Cpu, Vec::new()).neural_engine());
}

/// A loader of its own names its model, and its results are kept under that name:
/// never taken for the app's loader's results, nor theirs for its.
#[test]
fn a_loader_of_its_own_keeps_its_results_under_its_models_name() {
    fn own(_: Provider) -> Option<String> {
        Some("own-model".into())
    }
    let f = named_fixture(Provider::Cpu, Behaviour::default(), own);
    let photo = f.photo("a.raw");
    let plain = f.plain();
    export(&f.service, &photo, &plain, Cancel::NEVER).unwrap();
    let identity = crate::storage::Identity::read(&photo).unwrap();
    let own = key_named(
        f.service.cache(),
        &identity,
        Provider::Cpu,
        Some("own-model"),
    );
    assert!(own.contains("-own-model"));
    assert!(f.service.cache().contains(&own));
    assert!(
        !f.service
            .cache()
            .contains(&key(f.service.cache(), &identity, Provider::Cpu))
    );
    // The app's loader names nothing beyond the installed model off the Neural Engine,
    // so its keys are what they were.
    assert_eq!(
        key(f.service.cache(), &identity, Provider::Cpu),
        key_named(f.service.cache(), &identity, Provider::Cpu, None)
    );
}

/// A WebGPU model waits for its turn on the GPU to be dropped: the app's status checks
/// don't wait with it.
#[test]
fn a_model_slow_to_drop_does_not_hold_the_queue() {
    let f = fixture(Provider::WebGpu, Behaviour::default());
    export(&f.service, &f.photo("a.raw"), &f.plain(), Cancel::NEVER).unwrap();
    let gate = f.behaviour.drop_gate.lock().unwrap();
    let unloading = {
        let service = f.service.clone();
        std::thread::spawn(move || service.unload())
    };
    while !f.behaviour.dropping.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(1));
    }
    let (tx, rx) = mpsc::channel();
    let service = f.service.clone();
    std::thread::spawn(move || tx.send(service.busy()));
    let answered = rx.recv_timeout(Duration::from_secs(2));
    drop(gate);
    unloading.join().unwrap();
    assert_eq!(answered, Ok(false));
}

#[test]
fn unload_does_not_hang_when_worker_panics_dropping_model() {
    let f = fixture(
        Provider::Cpu,
        Behaviour {
            panic_on_drop: true,
            ..Default::default()
        },
    );
    let plain = f.plain();
    let (first, _a) = f.request(&f.photo("a.raw"), &plain, None);
    assert!(matches!(until_final(&first).last(), Some(State::Ready(_))));

    let started = std::time::Instant::now();
    f.service.unload();
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "unload waited for a dead worker ({:?})",
        started.elapsed()
    );
    assert!(
        !f.service.queue().unload,
        "worker_lost must clear queue.unload"
    );
}

#[test]
fn fallback_redirect_clears_stale_failure_on_destination_key() {
    let f = fixture(
        Provider::CoreML,
        Behaviour {
            gpu_poison_after: Some(0),
            ..Default::default()
        },
    );
    let photo = f.photo("a.raw");
    let plain = f.plain();
    // Seed a stale failure on the CPU fallback key (as left by an earlier failed
    // attempt before a provider toggle or model install).
    let cpu_key = key_at(f.service.cache(), &photo, Provider::Cpu).unwrap();
    f.service.queue().outcomes.insert(
        cpu_key,
        Outcome::Failed(Failure::other("stale cpu failure")),
    );
    // Hold the gate once the GPU run has started so the redirected CPU job stays
    // queued/running long enough for `entry()` to wake up and follow `Moved`.
    let service = f.service.clone();
    let export_thread = std::thread::spawn(move || export(&service, &photo, &plain, Cancel::NEVER));
    // Wait until CoreML has run its poisoned tile, then grab the gate to hold CPU
    // briefly so `entry()` observes `outcomes[cpu_key]` before CPU finishes.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while f.behaviour.runs.load(Ordering::SeqCst) == 0 && std::time::Instant::now() < deadline {
        std::thread::yield_now();
    }
    let gate = f.behaviour.gate.lock().unwrap();
    std::thread::sleep(Duration::from_millis(150));
    drop(gate);
    let result = export_thread.join().unwrap();
    assert!(
        result.is_ok(),
        "fallback redirect must not return a stale failure from the destination key: {:?}",
        result.err()
    );
}

#[test]
fn ensure_worker_does_not_spawn_thread_after_stop() {
    let f = fixture(Provider::Cpu, Behaviour::default());
    let photo = f.photo("a.raw");
    let plain = f.plain();
    let (at_hook_tx, at_hook_rx) = mpsc::channel();
    let (proceed_tx, proceed_rx) = mpsc::channel();
    let service = f.service.clone();
    let req_thread = std::thread::spawn(move || {
        crate::ensure_worker_hook::BEFORE_THREAD_LOCK.with(|h| {
            *h.borrow_mut() = Some(Box::new(move || {
                let _ = at_hook_tx.send(());
                let _ = proceed_rx.recv();
            }));
        });
        let identity = crate::storage::Identity::read(&photo).unwrap();
        service.request(Request {
            path: photo,
            file: identity,
            plain,
            region: None,
            wanted: Arc::new(AtomicBool::new(true)),
            sink: Arc::new(|_| {}),
        });
    });
    at_hook_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("request reached ensure_worker hook");
    let handle = f.service.stop();
    assert!(handle.is_none());
    proceed_tx.send(()).unwrap();
    req_thread.join().unwrap();
    assert!(
        f.service.thread.lock().unwrap().is_none(),
        "ensure_worker must not spawn a worker thread after stop() returned"
    );
}

#[test]
fn worker_lost_notifies_running_jobs_original_develop_listener() {
    let f = fixture(Provider::Cpu, Behaviour::default());
    let photo = f.photo("a.raw");
    let plain = f.plain();
    let gate = f.behaviour.gate.lock().unwrap();
    let (rx, _wanted) = f.request(&photo, &plain, None);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while f.service.queue().running.is_none() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(f.service.queue().running.is_some());
    // Simulate a panic escaping work() while the job is running -> worker_lost().
    f.service.worker_lost();
    let mut saw_failed = false;
    while let Ok(state) = rx.try_recv() {
        if let State::Failed(why) = state {
            assert!(why.contains("unexpectedly"), "{why}");
            saw_failed = true;
        }
    }
    assert!(
        saw_failed,
        "worker_lost must notify the running job's original Develop listener"
    );
    // While the worker thread is still winding down after worker_lost cleared
    // `served`, unload() must return promptly instead of waiting 5 seconds.
    let started = std::time::Instant::now();
    f.service.unload();
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "unload() waited {:?} even though worker_lost already cleared served",
        started.elapsed()
    );
    f.service.signal_stop();
    drop(gate);
    assert!(f.service.stop_within(Duration::from_secs(5)));
}
