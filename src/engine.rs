//! Private, on-demand native llama.cpp process. Only message text reaches the
//! local inference endpoint. No shell, proxy, disk cache or remote provider.
use crate::language::Language;
use serde_json::{json, Value};
use std::{
    env,
    io::{ErrorKind, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Mutex, OnceLock, TryLockError,
    },
    thread::sleep,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::HANDLE,
    Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG},
    System::{JobObjects::*, Threading::CREATE_NO_WINDOW},
};

const CANCELLED: &str = "已取消翻譯";
const IO_ERROR: &str = "無法連線至本機翻譯引擎";
const TIMEOUT: Duration = Duration::from_secs(55);
const PROBE_TIMEOUT: Duration = Duration::from_millis(500);
const LOAD_TIMEOUT: Duration = Duration::from_secs(15);
const FAILOVER_AFTER: Duration = Duration::from_secs(6);
const POLL: Duration = Duration::from_millis(120);

pub const MAX_JOBS: usize = 16;
const CPU_SLOTS: usize = 4;
pub const MIN_GPU_MIB: u32 = 3500;

/// UUID identifies a physical card even after GPU indices change.
/// Name, index, free memory and utilization are sampled at discovery time.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GpuInfo {
    pub index: u32,
    pub name: String,
    pub uuid: String,
    pub free_mib: u32,
    pub usage: u32,
}

/// Requested policy, distinct from the devices that actually loaded the model.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum DeviceChoice {
    #[default]
    Auto,
    Cpu,
    SingleGpu,
    DualGpu,
}

impl DeviceChoice {
    pub fn code(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Cpu => "cpu",
            Self::SingleGpu => "gpu",
            Self::DualGpu => "dual",
        }
    }

    pub fn from_code(code: &str) -> Self {
        match code {
            "cpu" => Self::Cpu,
            "gpu" => Self::SingleGpu,
            "dual" => Self::DualGpu,
            _ => Self::Auto,
        }
    }

    pub fn startup_override() -> Option<Self> {
        Self::override_from(
            env::args_os().skip(1).any(|arg| arg == "--cpu"),
            env::var("DISCORD_ZHTW_MAX_GPUS").ok().as_deref(),
        )
    }

    fn override_from(cpu: bool, limit: Option<&str>) -> Option<Self> {
        match (cpu, limit) {
            (true, _) | (_, Some("0")) => Some(Self::Cpu),
            (_, Some("1")) => Some(Self::SingleGpu),
            _ => None,
        }
    }

    fn workers(self, mut gpus: Vec<GpuInfo>, ids: &[String]) -> Vec<Worker> {
        // Never substitute an unselected card when an explicit UUID disappears.
        let requested = match self {
            Self::SingleGpu => &ids[..ids.len().min(1)],
            Self::DualGpu => &ids[..ids.len().min(2)],
            Self::Auto | Self::Cpu => &[],
        };
        gpus.retain(|gpu| {
            gpu.free_mib >= MIN_GPU_MIB
                && (requested.is_empty()
                    || requested
                        .iter()
                        .any(|id| id.eq_ignore_ascii_case(&gpu.uuid)))
        });
        if self == Self::Cpu || gpus.is_empty() {
            return vec![Worker::new(None, CPU_SLOTS)];
        }
        // Favor lightly loaded cards, then available VRAM within each group.
        gpus.sort_by_key(|gpu| (gpu.usage >= 40, std::cmp::Reverse(gpu.free_mib)));
        let dual = gpus.len() >= 2
            && (self == Self::DualGpu
                || (self == Self::Auto
                    && gpus[..2]
                        .iter()
                        .all(|gpu| gpu.free_mib >= 5500 && gpu.usage < 40)));
        gpus.into_iter()
            .take(if dual { 2 } else { 1 })
            .map(|gpu| {
                let slots = if dual || gpu.free_mib < 5000 {
                    8
                } else {
                    MAX_JOBS
                };
                Worker::new(Some(gpu), slots)
            })
            .collect()
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum DeviceMode {
    #[default]
    Standby,
    Cpu,
    Gpu,
    DualGpu,
    Mixed,
}

impl DeviceMode {
    fn from_servers(cpu: bool, gpus: usize) -> Self {
        match (cpu, gpus) {
            (false, 0) => Self::Standby,
            (true, 0) => Self::Cpu,
            (false, 1) => Self::Gpu,
            (false, _) => Self::DualGpu,
            (true, _) => Self::Mixed,
        }
    }
}

pub struct Engine {
    choice: DeviceChoice,
    ids: Vec<String>,
    devices: OnceLock<Vec<Worker>>,
    loads: Mutex<[usize; 2]>,
    stopped: AtomicBool,
}

// Use independent model replicas so each short message stays on one GPU.
// The first request probes devices on a worker thread, never on the UI thread.
impl Engine {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::with_choice(DeviceChoice::startup_override().unwrap_or_default())
    }

    #[cfg(test)]
    pub fn with_choice(choice: DeviceChoice) -> Self {
        Self::with_selection(choice, &[])
    }
    pub fn with_selection(choice: DeviceChoice, ids: &[String]) -> Self {
        Self {
            choice,
            ids: ids.to_vec(),
            devices: if choice == DeviceChoice::Cpu {
                OnceLock::from(choice.workers(Vec::new(), &[]))
            } else {
                OnceLock::new()
            },
            loads: Mutex::new([0; 2]),
            stopped: AtomicBool::new(false),
        }
    }

    fn workers(&self) -> &[Worker] {
        self.devices.get_or_init(|| {
            let stopped = || self.stopped.load(Ordering::Acquire);
            self.choice
                .workers(probe_gpus(&stopped).unwrap_or_default(), &self.ids)
        })
    }

    /// Called on a background thread. Wait for all replicas to finish loading
    /// (including fallback), without sending any text to the model.
    pub fn warm_up(&self) {
        if self.stopped.load(Ordering::Acquire) {
            return;
        }
        let devices = self.workers();
        std::thread::scope(|scope| {
            for (index, worker) in devices.iter().enumerate() {
                let peer = devices.get(1 - index);
                scope.spawn(move || {
                    let epoch = worker.epoch.load(Ordering::SeqCst);
                    let abort = || {
                        self.stopped.load(Ordering::Acquire)
                            || worker.epoch.load(Ordering::SeqCst) != epoch
                    };
                    let _ = worker.ready(epoch, &abort, peer);
                });
            }
        });
    }

    pub fn capacity(&self) -> usize {
        self.devices
            .get()
            .map_or(MAX_JOBS, |d| d.iter().map(|w| w.slots).sum())
    }
    #[cfg(test)]
    pub fn device_mode(&self) -> Option<DeviceMode> {
        self.device_snapshot().map(|(mode, _)| mode)
    }

    // Never run nvidia-smi or wait for a worker on the UI thread. At most two
    // process handles need checking. Only ready GPU metadata is returned.
    pub fn device_snapshot(&self) -> Option<(DeviceMode, Vec<GpuInfo>)> {
        if self.stopped.load(Ordering::Acquire) {
            return Some((DeviceMode::Standby, Vec::new()));
        }
        let Some(workers) = self.devices.get() else {
            return Some((DeviceMode::Standby, Vec::new()));
        };
        let mut cpu = workers.len() == 1 && workers[0].gpu.is_none();
        let mut gpus = Vec::new();
        for worker in workers {
            let live = worker
                .running
                .try_lock()
                .ok()?
                .as_mut()
                .and_then(|server| (server.ready && server.alive()).then_some(server.gpu));
            match (live, &worker.gpu) {
                (Some(true), Some(card)) => gpus.push(card.clone()),
                (Some(false), _) => cpu = true,
                _ => {}
            }
        }
        gpus.sort_unstable_by_key(|gpu| gpu.index);
        Some((DeviceMode::from_servers(cpu, gpus.len()), gpus))
    }
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        if let Some(devices) = self.devices.get() {
            for device in devices {
                device.stop();
            }
        }
    }
    pub fn translate(
        &self,
        input: &str,
        target: Language,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<String, String> {
        let stopped = || self.stopped.load(Ordering::Acquire);
        let abort = || stopped() || cancelled();
        if abort() {
            return Err(CANCELLED.into());
        }
        let devices = self.workers();
        if abort() {
            return Err(CANCELLED.into());
        }
        let index = {
            let mut loads = self.loads.lock().unwrap_or_else(|err| err.into_inner());
            let i = usize::from(devices.len() == 2 && loads[0] > loads[1]);
            loads[i] += 1;
            i
        };
        let peer = devices.get(1 - index);
        let result = devices[index].translate(input, target, &abort, peer);
        self.loads.lock().unwrap_or_else(|err| err.into_inner())[index] -= 1;
        if let Some(other) = peer.filter(|_| result.is_err() && !abort()) {
            return other.translate(input, target, &abort, None);
        }
        result
    }
}

struct Worker {
    gpu: Option<GpuInfo>,
    slots: usize,
    // Only worker threads wait on startup. stop() can interrupt a pending load.
    startup: Mutex<Option<Instant>>,
    running: Mutex<Option<Server>>,
    epoch: AtomicU64,
}

struct Server {
    child: Child,
    _job: OwnedHandle,
    endpoint: Endpoint,
    gpu: bool,
    ready: bool,
    started: Instant,
}

#[derive(Clone)]
struct Endpoint {
    addr: SocketAddr,
    key: String,
    alias: String,
}

impl Worker {
    fn new(gpu: Option<GpuInfo>, slots: usize) -> Self {
        Self {
            gpu,
            slots,
            startup: Mutex::new(None),
            running: Mutex::new(None),
            epoch: AtomicU64::new(0),
        }
    }

    pub fn stop(&self) {
        let mut state = self.running.lock().unwrap_or_else(|e| e.into_inner());
        self.epoch.fetch_add(1, Ordering::SeqCst);
        *state = None;
    }

    fn is_ready(&self) -> bool {
        self.running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
            .is_some_and(|s| s.ready && s.alive())
    }

    fn translate(
        &self,
        input: &str,
        target: Language,
        cancelled: &dyn Fn() -> bool,
        peer: Option<&Worker>,
    ) -> Result<String, String> {
        let epoch = self.epoch.load(Ordering::SeqCst);
        let abort = || self.epoch.load(Ordering::SeqCst) != epoch || cancelled();
        let endpoint = self.ready(epoch, &abort, peer)?;
        let language = target.prompt();
        let payload = json!({
            "model": endpoint.alias, "stream": false,
            "messages": [{ "role": "user", "content":
                format!("請將以下文字翻譯成{language}，保留所有阿拉伯數字、網址、表情符號和換行。只輸出翻譯結果，不要額外解釋：\n\n{input}") }],
            "temperature": 0.0, "top_k": 20, "top_p": 0.6, "repeat_penalty": 1.05,
            "max_tokens": (input.encode_utf16().count() * 3 + 48).clamp(96,1536),
        });
        let timeout = if input.len() <= 256 && peer.is_some_and(Worker::is_ready) {
            Duration::from_secs(12)
        } else {
            TIMEOUT
        };
        let result = endpoint.request(Some(&payload), &abort, Instant::now() + timeout)?;
        if abort() {
            return Err(CANCELLED.into());
        }
        let choice = &result["choices"][0];
        let text = choice["message"]["content"]
            .as_str()
            .unwrap_or_default()
            .trim();
        if text.is_empty() || choice["finish_reason"] == "length" {
            return Err("翻譯結果不完整".into());
        }
        Ok(text.to_owned())
    }

    fn ready(
        &self,
        epoch: u64,
        abort: &dyn Fn() -> bool,
        peer: Option<&Worker>,
    ) -> Result<Endpoint, String> {
        let mut retry_at = loop {
            if abort() {
                return Err(CANCELLED.into());
            }
            match self.startup.try_lock() {
                Ok(guard) => break guard,
                Err(TryLockError::WouldBlock) => sleep(Duration::from_millis(6)),
                Err(TryLockError::Poisoned(e)) => break e.into_inner(),
            }
        };

        // Do not make every queued message restart a failed replica.
        if retry_at.is_some_and(|t| t > Instant::now()) && peer.is_some_and(Worker::is_ready) {
            return Err(IO_ERROR.into());
        }
        *retry_at = None;
        let mut cpu_only = false;
        loop {
            if abort() {
                return Err(CANCELLED.into());
            }
            let current = {
                let mut state = self.running.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(server) = state.as_mut() {
                    if !server.alive() {
                        *state = None;
                    } else if server.ready {
                        return Ok(server.endpoint.clone());
                    }
                }
                state
                    .as_ref()
                    .map(|s| (s.endpoint.clone(), s.gpu, s.started))
            };
            let (endpoint, gpu, started) = if let Some(pair) = current {
                pair
            } else {
                let gpu = if cpu_only {
                    None
                } else {
                    self.gpu.as_ref().map(|card| card.uuid.as_str())
                };
                if abort() {
                    return Err(CANCELLED.into());
                }
                let server = Server::spawn(gpu, self.slots)?;
                let endpoint = server.endpoint.clone();
                let started = server.started;
                let mut state = self.running.lock().unwrap_or_else(|e| e.into_inner());
                if self.epoch.load(Ordering::SeqCst) != epoch {
                    return Err(CANCELLED.into());
                }
                *state = Some(server);
                (endpoint, gpu.is_some(), started)
            };

            // Retain a loading server across rapid channel changes. A cancelled
            // worker yields the startup lock and the next worker resumes polling.
            // Try a probe even after a long pause in case loading finished
            // while no channel needed translations.
            loop {
                if abort() {
                    return Err(CANCELLED.into());
                }
                if !self
                    .running
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_mut()
                    .is_some_and(Server::alive)
                {
                    break;
                }
                if let Ok(doc) = endpoint.request(None, abort, Instant::now() + PROBE_TIMEOUT) {
                    if !doc["data"].as_array().is_some_and(|models| {
                        models.iter().any(|model| model["id"] == endpoint.alias)
                    }) {
                        break;
                    }
                    let mut state = self.running.lock().unwrap_or_else(|e| e.into_inner());
                    let server = state.as_mut().ok_or(CANCELLED)?;
                    server.ready = true;
                    return Ok(endpoint);
                }
                if started.elapsed() >= LOAD_TIMEOUT
                    || (started.elapsed() >= FAILOVER_AFTER && peer.is_some_and(Worker::is_ready))
                {
                    break;
                }
                // Readiness polling is independent of the per-socket I/O timeout.
                sleep(Duration::from_millis(20));
            }
            if abort() {
                return Err(CANCELLED.into());
            }
            *self.running.lock().unwrap_or_else(|e| e.into_inner()) = None;
            if peer.is_some_and(Worker::is_ready) {
                *retry_at = Some(Instant::now() + Duration::from_secs(30));
                return Err(IO_ERROR.into());
            }
            if !gpu {
                return Err("無法啟動本機翻譯引擎".into());
            }
            cpu_only = true;
        }
    }
}

/// For the settings menu, including cards that cannot currently fit a model.
/// Run on a background thread. Each call uses one inventory query.
pub fn list_gpus() -> Vec<GpuInfo> {
    probe_gpus(&|| false).unwrap_or_default()
}

fn probe_gpus(abort: &dyn Fn() -> bool) -> Option<Vec<GpuInfo>> {
    let path = PathBuf::from(env::var_os("SystemRoot")?).join(r"System32\nvidia-smi.exe");
    let mut probe = Command::new(path)
        .args([
            "--query-gpu=index,uuid,memory.free,utilization.gpu,name",
            "--format=csv,noheader,nounits",
        ])
        .creation_flags(CREATE_NO_WINDOW.0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let start = Instant::now();
    while matches!(probe.try_wait(), Ok(None)) {
        if abort() || start.elapsed() >= Duration::from_secs(4) {
            let _ = probe.kill();
            let _ = probe.wait();
            return None;
        }
        sleep(Duration::from_millis(10));
    }
    let out = probe.wait_with_output().ok()?;
    out.status
        .success()
        .then(|| parse_gpus(&String::from_utf8_lossy(&out.stdout)))
}

fn parse_gpus(data: &str) -> Vec<GpuInfo> {
    let mut cards: Vec<GpuInfo> = Vec::new();
    for line in data.lines() {
        // The model name comes last so a comma in it does not split a field.
        let mut fields = line.splitn(5, ',').map(str::trim);
        let Some(index) = fields.next().and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        let (Some(id), Some(free), Some(usage), Some(name)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if !id.starts_with("GPU-")
            || id.len() <= 4
            || cards.iter().any(|gpu| gpu.uuid.eq_ignore_ascii_case(id))
        {
            continue;
        }
        cards.push(GpuInfo {
            index,
            name: name.trim_matches('"').to_owned(),
            uuid: id.to_owned(),
            free_mib: free.parse().unwrap_or(0),
            usage: usage.parse().unwrap_or(100),
        });
    }
    cards.sort_unstable_by_key(|gpu| gpu.index);
    cards
}

fn random_hex() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    // SAFETY: the slice is writable and the system provider needs no handle.
    unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }
        .ok()
        .map_err(|_| "無法建立本機驗證金鑰")?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn private_job() -> windows::core::Result<OwnedHandle> {
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: the successful CreateJobObjectW handle transfers once to Rust.
    // Windows copies the limits synchronously before the stack struct expires.
    unsafe {
        let job = CreateJobObjectW(None, None)?;
        let owned = OwnedHandle::from_raw_handle(job.0);
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const info).cast(),
            size_of_val(&info) as u32,
        )?;
        Ok(owned)
    }
}

impl Server {
    fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn spawn(gpu: Option<&str>, slots: usize) -> Result<Self, String> {
        let home = PathBuf::from(env::var_os("LOCALAPPDATA").ok_or("找不到本機資料夾")?)
            .join("DiscordZhTW");
        let model = home.join(r"Models\HY-MT1.5-1.8B-Q6_K.gguf");
        let exe = env::var_os("DISCORD_ZHTW_LLAMA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(r"Runtime\llama-server.exe"));
        if !exe.is_file() {
            return Err("找不到 llama-server，請檢查程式路徑".into());
        }
        if !model.metadata().is_ok_and(|m| m.len() == 1_474_785_216) {
            return Err("模型檔缺失，請執行 Get-Model.ps1".into());
        }
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| IO_ERROR)?;
        let addr = listener.local_addr().map_err(|_| IO_ERROR)?;
        let endpoint = Endpoint {
            addr,
            key: random_hex()?,
            alias: format!("zh-tw-{}", random_hex()?),
        };
        let job = private_job().map_err(|_| "無法建立本機翻譯程序群組")?;
        let mut command = Command::new(&exe);
        for (name, _) in env::vars_os() {
            if name
                .to_string_lossy()
                .to_ascii_uppercase()
                .starts_with("LLAMA_")
            {
                command.env_remove(name);
            }
        }
        command
            .current_dir(exe.parent().ok_or("找不到引擎資料夾")?)
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .env("LLAMA_API_KEY", &endpoint.key)
            .env("CUDA_VISIBLE_DEVICES", gpu.unwrap_or("-1"))
            .arg("-m")
            .arg(model)
            .arg("-a")
            .arg(&endpoint.alias)
            .args([
                "--host",
                "127.0.0.1",
                "--port",
                &addr.port().to_string(),
                "--device",
                if gpu.is_some() { "CUDA0" } else { "none" },
                "-ngl",
                if gpu.is_some() { "99" } else { "0" },
                "-c",
                if gpu.is_some() && slots == MAX_JOBS {
                    "16384"
                } else {
                    "8192"
                },
                "-np",
                &if gpu.is_some() { slots } else { CPU_SLOTS }.to_string(),
                "--kv-unified",
                "--kv-unified-per-slot",
                "4096",
                "--cont-batching",
                "--flash-attn",
                if gpu.is_some() { "on" } else { "auto" },
                "-t",
                &if gpu.is_some() {
                    4
                } else {
                    std::thread::available_parallelism().map_or(4, |n| n.get().min(8))
                }
                .to_string(),
                "--offline",
                "--no-webui",
                "--no-slots",
                "--log-disable",
                "--cache-ram",
                "0",
                "--sleep-idle-seconds",
                "180",
            ]);
        drop(listener);
        let mut child = command.spawn().map_err(|_| "無法開啟本機模型")?;
        // SAFETY: both handles are borrowed for this call and outlive it.
        if unsafe {
            AssignProcessToJobObject(HANDLE(job.as_raw_handle()), HANDLE(child.as_raw_handle()))
        }
        .is_err()
        {
            let _ = child.kill();
            return Err("無法管理本機翻譯程序".into());
        }
        Ok(Self {
            child,
            _job: job,
            endpoint,
            gpu: gpu.is_some(),
            ready: false,
            started: Instant::now(),
        })
    }
}

// OwnedHandle drops the kill-on-close job when the engine or its server is
// dropped, including while a worker still owns a cloned Endpoint.
impl Endpoint {
    fn request(
        &self,
        body: Option<&Value>,
        abort: &dyn Fn() -> bool,
        deadline: Instant,
    ) -> Result<Value, String> {
        let (route, json) = match body {
            Some(payload) => ("POST /v1/chat/completions", payload.to_string()),
            None => ("GET /v1/models", String::new()),
        };
        let mut stream = TcpStream::connect_timeout(&self.addr, POLL).map_err(|_| IO_ERROR)?;
        stream.set_read_timeout(Some(POLL)).map_err(|_| IO_ERROR)?;
        stream.set_write_timeout(Some(POLL)).map_err(|_| IO_ERROR)?;
        if abort() {
            return Err(CANCELLED.into());
        }
        let req = format!(
            "{route} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
            self.addr,
            self.key,
            json.len()
        );
        stream.write_all(req.as_bytes()).map_err(|_| IO_ERROR)?;
        let mut bytes = Vec::new();
        let mut buf = [0u8; 8192];
        let mut expected = None;
        loop {
            if abort() {
                return Err(CANCELLED.into());
            }
            if Instant::now() >= deadline {
                return Err("本機模型回應逾時".into());
            }
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) if bytes.len() + n <= 2_097_152 => {
                    bytes.extend_from_slice(&buf[..n]);
                    if expected.is_none() {
                        expected = response_len(&bytes);
                    }
                    if expected == Some(bytes.len()) {
                        break;
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                _ => return Err(IO_ERROR.into()),
            }
        }
        // The bundled server sends a non-streaming JSON body. Do not wait
        // for TCP shutdown after its last byte or parse an incomplete body.
        if expected.is_some_and(|n| n != bytes.len()) {
            return Err(IO_ERROR.into());
        }
        let text = std::str::from_utf8(&bytes).map_err(|_| IO_ERROR)?;
        let (header, response) = text.split_once("\r\n\r\n").ok_or(IO_ERROR)?;
        if header.split_ascii_whitespace().nth(1) != Some("200") {
            return Err(IO_ERROR.into());
        }
        serde_json::from_str(response).map_err(|_| "本機模型回應格式錯誤".into())
    }
}

fn response_len(bytes: &[u8]) -> Option<usize> {
    let end = bytes.windows(4).position(|w| w == b"\r\n\r\n")?;
    let header = std::str::from_utf8(&bytes[..end]).ok()?;
    let size = header.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case("Content-Length")
            .then(|| value.trim().parse::<usize>().ok())?
    })?;
    (end + 4).checked_add(size)
}

#[test]
fn device_preferences_and_launch_overrides() {
    use DeviceChoice::*;
    for choice in [Auto, Cpu, SingleGpu, DualGpu] {
        assert_eq!(DeviceChoice::from_code(choice.code()), choice);
    }
    assert_eq!(DeviceChoice::from_code("unknown"), Auto);
    assert_eq!(DeviceChoice::default(), Auto);
    assert_eq!(DeviceChoice::override_from(true, Some("1")), Some(Cpu));
    assert_eq!(DeviceChoice::override_from(false, Some("0")), Some(Cpu));
    assert_eq!(
        DeviceChoice::override_from(false, Some("1")),
        Some(SingleGpu)
    );
    assert_eq!(DeviceChoice::override_from(false, Some("2")), None);
    assert_eq!(DeviceChoice::override_from(false, None), None);
}

#[test]
fn device_policy_and_fallback_without_hardware() {
    use DeviceChoice::*;
    let idle = parse_gpus("0,GPU-a,5500,39,Card\n1,GPU-b,6200,0,Card");
    let busy = parse_gpus("0,GPU-a,3500,60,Card\n1,GPU-b,4300,20,Card");
    let one = parse_gpus("0,GPU-a,3499,0,Card\n1,GPU-b,3500,90,Card");
    let unavailable = parse_gpus("0,GPU-a,3499,0,Card");
    let devices = Auto.workers(idle.clone(), &["GPU-unrelated".into()]);
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[0].gpu.as_ref().unwrap().uuid, "GPU-b");
    assert_eq!(devices[1].gpu.as_ref().unwrap().uuid, "GPU-a");
    assert_eq!(Auto.workers(busy.clone(), &[]).len(), 1);
    assert_eq!(DualGpu.workers(busy, &[]).len(), 2);
    let single = SingleGpu.workers(idle.clone(), &[]);
    assert_eq!(single.len(), 1);
    assert_eq!(single[0].slots, MAX_JOBS);
    let degraded = DualGpu.workers(one, &[]);
    assert_eq!(degraded.len(), 1);
    assert_eq!(degraded[0].gpu.as_ref().unwrap().uuid, "GPU-b");
    assert_eq!(degraded[0].slots, 8);
    for list in [
        Cpu.workers(idle, &["GPU-b".into()]),
        DualGpu.workers(unavailable, &[]),
        SingleGpu.workers(vec![], &[]),
    ] {
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].gpu, None);
        assert_eq!(list[0].slots, CPU_SLOTS);
    }
}

#[test]
fn gpu_list_includes_low_memory_and_deduplicates_by_uuid_only() {
    let cards = parse_gpus(
        "2, GPU-b, 1100, 5, GeForce RTX 5070 Ti\r\n\
         0, GPU-a, 10000, 10, GeForce RTX 5070 Ti\r\n\
         1, GPU-c, [N/A], [N/A], \"GPU, model\"\r\n\
         3, GPU-b, 1100, 5, GeForce RTX 5070 Ti\r\ninvalid",
    );
    assert_eq!(cards.len(), 3);
    assert_eq!(cards[0].name, cards[2].name);
    assert_eq!(cards[0].uuid, "GPU-a");
    assert_eq!(cards[1].name, "GPU, model");
    assert_eq!(cards[1].free_mib, 0);
    assert_eq!(cards[2].index, 2);
    assert_eq!(cards[2].free_mib, 1100);
}

#[test]
fn explicit_cards_follow_uuid_after_renumbering() {
    use DeviceChoice::*;
    let first = parse_gpus("0,GPU-a,10000,0,Card\n1,GPU-b,5000,90,Card");
    let swapped = parse_gpus("0,GPU-b,5000,90,Card\n1,GPU-a,10000,0,Card");
    for (cards, index) in [(first, 1), (swapped, 0)] {
        let workers = SingleGpu.workers(cards, &["GPU-b".into(), "GPU-a".into()]);
        assert_eq!(workers.len(), 1);
        let card = workers[0].gpu.as_ref().unwrap();
        assert_eq!(card.index, index);
        assert_eq!(card.uuid, "GPU-b");
    }
}

#[test]
fn unavailable_or_repeated_ids_do_not_enlist_another_gpu() {
    use DeviceChoice::*;
    let cards = parse_gpus(
        "0,GPU-a,16000,0,Card\n1,GPU-b,3500,80,Card\n2,GPU-c,3499,0,Card\n3,GPU-d,7500,0,Card",
    );
    let pair = DualGpu.workers(cards.clone(), &["GPU-b".into(), "GPU-d".into()]);
    assert_eq!(pair.len(), 2);
    assert_eq!(pair[0].gpu.as_ref().unwrap().uuid, "GPU-d");
    assert_eq!(pair[1].gpu.as_ref().unwrap().uuid, "GPU-b");
    for id in ["GPU-b", "GPU-c", "GPU-missing"] {
        let one = DualGpu.workers(cards.clone(), &[id.into(), "GPU-b".into()]);
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].gpu.as_ref().unwrap().uuid, "GPU-b");
    }
    for cpu in [
        SingleGpu.workers(cards.clone(), &["GPU-c".into()]),
        DualGpu.workers(cards, &["GPU-c".into(), "GPU-missing".into()]),
    ] {
        assert_eq!(cpu.len(), 1);
        assert!(cpu[0].gpu.is_none());
    }
}

#[test]
fn switching_does_not_reactivate_a_stopped_engine() {
    let cpu = Engine::with_choice(DeviceChoice::Cpu);
    assert_eq!(cpu.capacity(), CPU_SLOTS);
    assert_eq!(cpu.device_mode(), Some(DeviceMode::Cpu));
    let old = Engine::with_choice(DeviceChoice::DualGpu);
    old.stop();
    old.warm_up();
    assert!(old.devices.get().is_none());
    assert_eq!(old.device_mode(), Some(DeviceMode::Standby));
}

#[test]
fn device_modes_follow_live_servers() {
    use DeviceMode::*;
    assert_eq!(DeviceMode::from_servers(false, 0), Standby);
    assert_eq!(DeviceMode::from_servers(true, 0), Cpu);
    assert_eq!(DeviceMode::from_servers(false, 1), Gpu);
    assert_eq!(DeviceMode::from_servers(false, 2), DualGpu);
    assert_eq!(DeviceMode::from_servers(true, 1), Mixed);
    let mut engine = Engine::new();
    engine.devices =
        OnceLock::from(DeviceChoice::SingleGpu.workers(parse_gpus("0,GPU-a,4200,0,Card"), &[]));
    assert_eq!(engine.device_mode(), Some(Standby));
    assert_eq!(engine.device_snapshot(), Some((Standby, vec![])));
    {
        let _busy = engine.devices.get().unwrap()[0].running.lock().unwrap();
        assert_eq!(engine.device_mode(), None);
    }
    engine.devices = OnceLock::from(vec![Worker::new(None, CPU_SLOTS)]);
    assert_eq!(engine.device_mode(), Some(Cpu));
    engine.stop();
    assert_eq!(engine.device_mode(), Some(Standby));
}

#[test]
fn response_framing() {
    let bytes = b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\n{}";
    assert_eq!(response_len(&bytes[..bytes.len() - 3]), None);
    assert_eq!(response_len(&bytes[..bytes.len() - 1]), Some(bytes.len()));
    assert_eq!(response_len(bytes), Some(bytes.len()));
}
