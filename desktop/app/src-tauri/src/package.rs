//! Whether the app runs from an MSIX package: Windows starts an MSIX app from the package's
//! `windows.startupTask` and not from the registry.

/// Whether `exe` lies under `WindowsApps`, where Windows installs an MSIX package.
///
/// The NSIS installer puts the app under `%LOCALAPPDATA%\Homeflight`; the Store package runs
/// from `C:\Program Files\WindowsApps\<PackageFullName>\homeflight.exe`.
#[must_use]
pub fn packaged_in(exe: &str) -> bool {
    exe.split(['\\', '/'])
        .any(|part| part.eq_ignore_ascii_case("WindowsApps"))
}

/// Whether this process runs from an MSIX package.
#[must_use]
pub fn packaged() -> bool {
    std::env::current_exe().is_ok_and(|exe| packaged_in(&exe.to_string_lossy()))
}
