//! The clock every browser stamp is on, in microseconds: CLOCK_MONOTONIC on Linux and
//! macOS, QueryPerformanceCounter on Windows. The engine, the runtime and this tool read the
//! same one, so their stamps line up.

#[cfg(unix)]
pub fn now_us() -> u64 {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: clock_gettime writes the timespec it is given.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) };
    now.tv_sec as u64 * 1_000_000 + now.tv_nsec as u64 / 1000
}

#[cfg(windows)]
pub fn now_us() -> u64 {
    #[link(name = "kernel32")]
    extern "system" {
        fn QueryPerformanceCounter(count: *mut i64) -> i32;
        fn QueryPerformanceFrequency(frequency: *mut i64) -> i32;
    }
    static FREQUENCY: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let frequency = *FREQUENCY.get_or_init(|| {
        let mut frequency = 0i64;
        // SAFETY: the call writes one i64 through a valid pointer; it never fails on
        // Windows XP and later.
        unsafe { QueryPerformanceFrequency(&mut frequency) };
        frequency.max(1) as u64
    });
    let mut count = 0i64;
    // SAFETY: as above.
    unsafe { QueryPerformanceCounter(&mut count) };
    (u128::from(count.max(0) as u64) * 1_000_000 / u128::from(frequency)) as u64
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_clock_only_goes_forward() {
        let first = super::now_us();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let second = super::now_us();
        assert!(second >= first + 1_000, "{first} then {second}");
    }
}
