fn main() {
    #[cfg(target_os = "windows")]
    {
        let mut res = winres::WindowsResource::new();
        res.set("ProductName", "EraCore Launcher");
        res.set("FileDescription", "Official Modpack Installer for EraCore Server");
        res.set("CompanyName", "EraCore Project");
        res.set("LegalCopyright", "Copyright (c) 2026 EraCore");
        let _ = res.compile();
    }
}
