//! Lock-free video pipeline counters, flushed to `deskstream-diag.log` once per second.
//!
//! Design goals:
//! * Zero per-frame disk I/O: hot paths only do relaxed atomic adds.
//! * Global statics, so hooks need no signature changes (easy to re-apply on top of any commit).
//! * One reporter thread per process; it writes at most one line per role per second, and
//!   only when that role was active during the window.
//!
//! Log lines (component = "video", event = "host_stats" | "viewer_stats"), detail is key=value.

use crate::core::diag_log::log_diag;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct VideoDiag {
    // ---- host ----
    /// 0 = unknown, 1 = DXGI, 2 = GDI
    pub capture_backend: AtomicU8,
    pub cap_frames: AtomicU64,
    pub cap_timeouts: AtomicU64,
    pub cap_us: AtomicU64,
    pub cap_dxgi_fallbacks: AtomicU64,
    pub pop_empty: AtomicU64,
    pub skipped_dup: AtomicU64,
    pub hash_us: AtomicU64,
    pub nv12_us: AtomicU64,
    pub encoded_frames: AtomicU64,
    pub enc_us: AtomicU64,
    pub enc_max_us: AtomicU64,
    pub enc_empty_outputs: AtomicU64,
    pub enc_bytes: AtomicU64,
    pub keyframes_forced: AtomicU64,
    pub rtp_sent: AtomicU64,
    pub rtp_sent_bytes: AtomicU64,
    pub write_sample_us: AtomicU64,
    pub rtp_queue_full_waits: AtomicU64,

    // ---- viewer ----
    pub rtp_recv: AtomicU64,
    pub rtp_recv_bytes: AtomicU64,
    pub au_assembled: AtomicU64,
    pub au_dropped_wait_idr: AtomicU64,
    pub au_send_timeouts: AtomicU64,
    pub pli_sent: AtomicU64,
    pub dec_in: AtomicU64,
    pub dec_out: AtomicU64,
    pub dec_us: AtomicU64,
    pub dec_max_us: AtomicU64,
    pub dec_errors: AtomicU64,
    pub rgba_us: AtomicU64,
    pub store_frames: AtomicU64,
    pub ipc_polls: AtomicU64,
    pub ipc_hits: AtomicU64,
    pub ipc_take_us: AtomicU64,
    // reported by the frontend once per second
    pub fe_frames: AtomicU64,
    pub fe_ipc_ms_x10: AtomicU64,
    pub fe_copy_ms_x10: AtomicU64,
    pub fe_put_ms_x10: AtomicU64,
    pub fe_polls: AtomicU64,
    pub fe_empty_polls: AtomicU64,
    pub fe_raf_ticks: AtomicU64,
}

static DIAG: OnceLock<VideoDiag> = OnceLock::new();
static REPORTER_STARTED: AtomicBool = AtomicBool::new(false);
static SESSION: Mutex<String> = Mutex::new(String::new());

#[inline]
pub fn vd() -> &'static VideoDiag {
    DIAG.get_or_init(VideoDiag::default)
}

#[inline]
pub fn add_us(counter: &AtomicU64, since: Instant) {
    counter.fetch_add(since.elapsed().as_micros() as u64, Relaxed);
}

#[inline]
pub fn max_us(counter: &AtomicU64, since: Instant) {
    counter.fetch_max(since.elapsed().as_micros() as u64, Relaxed);
}

/// Idempotent. Call when a session starts (host or viewer side).
pub fn start_reporter(session_id: &str) {
    if !session_id.is_empty() {
        if let Ok(mut s) = SESSION.lock() {
            *s = session_id.to_string();
        }
    }
    if REPORTER_STARTED.swap(true, Relaxed) {
        return;
    }
    std::thread::Builder::new()
        .name("video-diag".into())
        .spawn(reporter_loop)
        .ok();
}

#[derive(Clone)]
struct Snap {
    v: [u64; 39],
}

fn snapshot(d: &VideoDiag) -> Snap {
    let a = |c: &AtomicU64| c.load(Relaxed);
    Snap {
        v: [
            a(&d.cap_frames),           // 0
            a(&d.cap_timeouts),         // 1
            a(&d.cap_us),               // 2
            a(&d.pop_empty),            // 3
            a(&d.skipped_dup),          // 4
            a(&d.hash_us),              // 5
            a(&d.nv12_us),              // 6
            a(&d.encoded_frames),       // 7
            a(&d.enc_us),               // 8
            a(&d.enc_empty_outputs),    // 9
            a(&d.enc_bytes),            // 10
            a(&d.rtp_sent),             // 11
            a(&d.rtp_sent_bytes),       // 12
            a(&d.write_sample_us),      // 13
            a(&d.rtp_recv),             // 14
            a(&d.rtp_recv_bytes),       // 15
            a(&d.au_assembled),         // 16
            a(&d.au_dropped_wait_idr),  // 17
            a(&d.au_send_timeouts),     // 18
            a(&d.pli_sent),             // 19
            a(&d.dec_in),               // 20
            a(&d.dec_out),              // 21
            a(&d.dec_us),               // 22
            a(&d.dec_errors),           // 23
            a(&d.rgba_us),              // 24
            a(&d.store_frames),         // 25
            a(&d.ipc_polls),            // 26
            a(&d.ipc_hits),             // 27
            a(&d.ipc_take_us),          // 28
            a(&d.fe_frames),            // 29
            a(&d.fe_ipc_ms_x10),        // 30
            a(&d.fe_copy_ms_x10),       // 31
            a(&d.fe_put_ms_x10),        // 32
            a(&d.fe_polls),             // 33
            a(&d.fe_empty_polls),       // 34
            a(&d.fe_raf_ticks),         // 35
            a(&d.cap_dxgi_fallbacks),   // 36
            a(&d.keyframes_forced),     // 37
            a(&d.rtp_queue_full_waits), // 38
        ],
    }
}

fn avg_ms(sum_us: u64, n: u64) -> f64 {
    if n == 0 {
        0.0
    } else {
        sum_us as f64 / n as f64 / 1000.0
    }
}

fn reporter_loop() {
    let d = vd();
    let mut prev = snapshot(d);
    let mut last = Instant::now();
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let now = Instant::now();
        let dt = now.duration_since(last).as_secs_f64().max(0.001);
        last = now;
        let cur = snapshot(d);
        let dl = |i: usize| cur.v[i].saturating_sub(prev.v[i]);
        let rate = |i: usize| dl(i) as f64 / dt;
        let sid = SESSION.lock().map(|s| s.clone()).unwrap_or_default();

        // ---- host ----
        if dl(0) + dl(1) + dl(7) + dl(4) + dl(3) > 0 {
            let backend = match d.capture_backend.load(Relaxed) {
                1 => "DXGI",
                2 => "GDI",
                _ => "?",
            };
            let enc_max = d.enc_max_us.swap(0, Relaxed);
            let detail = format!(
                "capture_backend={backend} captured_fps={:.1} cap_timeouts={} avg_capture_ms={:.2} \
                 pop_empty={} skipped_dup={} avg_hash_ms={:.2} avg_nv12_ms={:.2} \
                 encoded_fps={:.1} avg_encode_ms={:.2} max_encode_ms={:.1} enc_empty_out={} \
                 enc_kbps={:.0} kf_forced={} rtp_sent={} sent_kbps={:.0} avg_write_sample_ms={:.2} \
                 dxgi_fallbacks_total={}",
                rate(0),
                dl(1),
                avg_ms(dl(2), dl(0)),
                dl(3),
                dl(4),
                avg_ms(dl(5), dl(0) + dl(4)),
                avg_ms(dl(6), dl(7).max(1)),
                rate(7),
                avg_ms(dl(8), dl(7).max(1)),
                enc_max as f64 / 1000.0,
                dl(9),
                dl(10) as f64 * 8.0 / 1000.0 / dt,
                dl(37),
                dl(11),
                dl(12) as f64 * 8.0 / 1000.0 / dt,
                avg_ms(dl(13), dl(11)),
                cur.v[36],
            );
            log_diag(&sid, "host", "video", "host_stats", &detail);
        }

        // ---- viewer ----
        if dl(14) + dl(16) + dl(20) + dl(26) + dl(35) > 0 {
            let dec_max = d.dec_max_us.swap(0, Relaxed);
            let fe_n = dl(29);
            let detail = format!(
                "rtp_recv={} recv_kbps={:.0} au_assembled={} au_dropped_wait_idr={} \
                 au_send_timeouts={} pli_sent={} dec_in={} decoded_fps={:.1} avg_decode_ms={:.2} \
                 max_decode_ms={:.1} dec_errors={} avg_nv12_to_rgba_ms={:.2} stored_fps={:.1} \
                 ipc_polls={} ipc_hits={} avg_backend_take_ms={:.2} \
                 fe_rendered_fps={:.1} fe_avg_ipc_ms={:.1} fe_avg_copy_ms={:.1} fe_avg_put_ms={:.1} \
                 fe_polls={} fe_empty_polls={} fe_raf_ticks={}",
                dl(14),
                dl(15) as f64 * 8.0 / 1000.0 / dt,
                dl(16),
                dl(17),
                dl(18),
                dl(19),
                dl(20),
                rate(21),
                avg_ms(dl(22), dl(20).max(1)),
                dec_max as f64 / 1000.0,
                dl(23),
                avg_ms(dl(24), dl(25).max(1)),
                rate(25),
                dl(26),
                dl(27),
                avg_ms(dl(28), dl(27).max(1)),
                rate(29),
                if fe_n == 0 {
                    0.0
                } else {
                    dl(30) as f64 / 10.0 / fe_n as f64
                },
                if fe_n == 0 {
                    0.0
                } else {
                    dl(31) as f64 / 10.0 / fe_n as f64
                },
                if fe_n == 0 {
                    0.0
                } else {
                    dl(32) as f64 / 10.0 / fe_n as f64
                },
                dl(33),
                dl(34),
                dl(35),
            );
            log_diag(&sid, "viewer", "video", "viewer_stats", &detail);
        }
        prev = cur;
    }
}

/// Frontend -> backend: one aggregate per second from RemoteViewport.tsx.
#[tauri::command]
pub fn report_viewer_render_stats_cmd(
    frames: u64,
    ipc_ms_sum: f64,
    copy_ms_sum: f64,
    put_ms_sum: f64,
    polls: u64,
    empty_polls: u64,
    raf_ticks: u64,
) {
    let d = vd();
    d.fe_frames.fetch_add(frames, Relaxed);
    d.fe_ipc_ms_x10
        .fetch_add((ipc_ms_sum * 10.0) as u64, Relaxed);
    d.fe_copy_ms_x10
        .fetch_add((copy_ms_sum * 10.0) as u64, Relaxed);
    d.fe_put_ms_x10
        .fetch_add((put_ms_sum * 10.0) as u64, Relaxed);
    d.fe_polls.fetch_add(polls, Relaxed);
    d.fe_empty_polls.fetch_add(empty_polls, Relaxed);
    d.fe_raf_ticks.fetch_add(raf_ticks, Relaxed);
}
