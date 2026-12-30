#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use zip::ZipArchive;

const APP_TITLE: &str = "ERA CORE LAUNCHER // 2.1";
const SERVER_IP: &str = "play.era-core.online:25589";
const SITE_URL: &str = "https://era-core.online";
const FORGE_VERSION: &str = "1.20.1-forge-47.4.0";
const FORGE_INSTALLER_URL: &str = concat!(
    "https://maven.minecraftforge",
    ".net/net/minecraftforge/forge/1.20.1-47.4.0/forge-1.20.1-47.4.0-installer.jar"
);
const GITHUB_API_LATEST: &str = concat!(
    "https://api.github",
    ".com/repos/chudak-chelovek/eracore-modpack/releases/latest"
);

#[derive(Clone, PartialEq)]
enum Tab {
    Home,
    Settings,
    Logs,
}

#[derive(Clone)]
struct DetectedLauncher {
    name: String,
    game_dir: PathBuf,
    exe_path: Option<PathBuf>,
}

#[derive(Clone)]
struct SharedState {
    progress: f32,
    status_text: String,
    logs: Vec<String>,
    is_installing: bool,
    done: bool,
    installed_version: Option<String>,
}

struct EraLauncherApp {
    active_tab: Tab,
    launchers: Vec<DetectedLauncher>,
    selected_launcher_idx: usize,
    custom_path: String,
    use_custom_path: bool,
    clean_mods: bool,
    overwrite_options: bool,
    ram_mb: u32,
    state: Arc<Mutex<SharedState>>,
}

impl Default for EraLauncherApp {
    fn default() -> Self {
        let launchers = detect_installed_launchers();
        let default_dir = launchers
            .first()
            .map(|l| l.game_dir.to_string_lossy().to_string())
            .unwrap_or_else(|| ".minecraft".to_string());

        let installed_ver = check_installed_version(Path::new(&default_dir));

        Self {
            active_tab: Tab::Home,
            launchers,
            selected_launcher_idx: 0,
            custom_path: default_dir,
            use_custom_path: false,
            clean_mods: true,
            overwrite_options: true,
            ram_mb: 4096,
            state: Arc::new(Mutex::new(SharedState {
                progress: if installed_ver.is_some() { 1.0 } else { 0.0 },
                status_text: if let Some(ref v) = installed_ver {
                    format!("Установлена актуальная сборка ({})", v)
                } else {
                    "Готово к автоматической установке сборки".to_string()
                },
                logs: vec!["[СИСТЕМА] Лаунчер обновления ERA CORE инициализирован.".to_string()],
                is_installing: false,
                done: installed_ver.is_some(),
                installed_version: installed_ver,
            })),
        }
    }
}
fn check_installed_version(dir: &Path) -> Option<String> {
    let target = if is_instance_based_launcher(dir) {
        dir.join("minecraft").join("eracore_version.txt")
    } else {
        dir.join("eracore_version.txt")
    };
    fs::read_to_string(target)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn detect_installed_launchers() -> Vec<DetectedLauncher> {
    let mut found = Vec::new();

    if let Some(roaming) = dirs::data_dir() {
        let prism_instances = roaming.join("PrismLauncher").join("instances");
        if prism_instances.exists() {
            let exe = dirs::data_local_dir()
                .map(|l| l.join("Programs").join("PrismLauncher").join("prismlauncher.exe"))
                .filter(|p| p.exists());
            found.push(DetectedLauncher {
                name: "Prism Launcher (Отдельный профиль)".to_string(),
                game_dir: prism_instances.join("EraCore 2.0"),
                exe_path: exe,
            });
        }

        let default_mc = if cfg!(target_os = "windows") {
            roaming.join(".minecraft")
        } else if cfg!(target_os = "macos") {
            dirs::home_dir()
                .map(|h| h.join("Library").join("Application Support").join("minecraft"))
                .unwrap_or_else(|| PathBuf::from(".minecraft"))
        } else {
            dirs::home_dir()
                .map(|h| h.join(".minecraft"))
                .unwrap_or_else(|| PathBuf::from(".minecraft"))
        };

        let tlauncher_exe = roaming.join(".tlauncher").join("TLauncher.exe");
        let legacy_exe = roaming.join(".tlauncher").join("legacy").join("Minecraft.exe");
        let official_exe = PathBuf::from("C:\\XboxGames\\Minecraft Launcher\\Content\\Minecraft.exe");

        if tlauncher_exe.exists() {
            found.push(DetectedLauncher {
                name: "TLauncher (.minecraft)".to_string(),
                game_dir: default_mc.clone(),
                exe_path: Some(tlauncher_exe),
            });
        }
        if legacy_exe.exists() {
            found.push(DetectedLauncher {
                name: "Legacy Launcher (.minecraft)".to_string(),
                game_dir: default_mc.clone(),
                exe_path: Some(legacy_exe),
            });
        }
        if found.is_empty() || official_exe.exists() {
            found.push(DetectedLauncher {
                name: "Стандартный Minecraft (.minecraft)".to_string(),
                game_dir: default_mc,
                exe_path: if official_exe.exists() { Some(official_exe) } else { None },
            });
        }
    }

    if found.is_empty() {
        found.push(DetectedLauncher {
            name: "Папка по умолчанию (.minecraft)".to_string(),
            game_dir: PathBuf::from(".minecraft"),
            exe_path: None,
        });
    }

    found
}

fn is_instance_based_launcher(target: &Path) -> bool {
    let s = target.to_string_lossy().to_lowercase();
    s.contains("instances")
        || target.join("mmc-pack.json").exists()
        || target
            .parent()
            .map(|p| p.join("mmc-pack.json").exists())
            .unwrap_or(false)
}

fn update_status(state: &Arc<Mutex<SharedState>>, progress: f32, status: &str, log: Option<&str>) {
    if let Ok(mut s) = state.lock() {
        s.progress = progress.clamp(0.0, 1.0);
        s.status_text = status.to_string();
        if let Some(msg) = log {
            s.logs.push(format!("> {}", msg));
        }
    }
}

fn fetch_latest_tag() -> Option<String> {
    let resp = ureq::get(GITHUB_API_LATEST)
        .set("User-Agent", "EraCore-Modpack-Updater/2.1")
        .call()
        .ok()?;
    let body = resp.into_string().ok()?;
    let marker = "\"tag_name\":\"";
    let start = body.find(marker)? + marker.len();
    let end = body[start..].find('"')? + start;
    Some(body[start..end].to_string())
}

fn download_file(
    url: &str,
    dest: &Path,
    state: &Arc<Mutex<SharedState>>,
    start_p: f32,
    end_p: f32,
    label: &str,
) -> Result<(), String> {
    let resp = ureq::get(url)
        .set("User-Agent", "EraCore-Modpack-Updater/2.1")
        .call()
        .map_err(|e| format!("Ошибка сети: {}", e))?;

    let total: u64 = resp
        .header("Content-Length")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);

    let mut reader = resp.into_reader();
    let mut file = File::create(dest).map_err(|e| format!("Ошибка создания файла: {}", e))?;
    let mut buf = [0u8; 32768];
    let mut downloaded: u64 = 0;

    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("Ошибка чтения потока: {}", e))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])
            .map_err(|e| format!("Ошибка записи на диск: {}", e))?;
        downloaded += n as u64;
        if total > 0 {
            let ratio = downloaded as f32 / total as f32;
            let p = start_p + ratio * (end_p - start_p);
            let mb_done = downloaded as f32 / 1_048_576.0;
            let mb_total = total as f32 / 1_048_576.0;
            update_status(
                state,
                p,
                &format!("{}: {:.1} / {:.1} МБ", label, mb_done, mb_total),
                None,
            );
        }
    }
    Ok(())
}

fn setup_prism_instance(instance_root: &Path, ram_mb: u32) -> Result<PathBuf, String> {
    fs::create_dir_all(instance_root).map_err(|e| format!("Ошибка создания инстанса: {}", e))?;
    let game_dir = instance_root.join("minecraft");
    fs::create_dir_all(&game_dir).map_err(|e| format!("Ошибка создания папки minecraft: {}", e))?;

    let mmc_pack = r#"{
    "components": [
        { "cachedName": "LWJGL 3", "cachedVersion": "3.3.1", "cachedVolatile": true, "dependencyOnly": true, "uid": "org.lwjgl3", "version": "3.3.1" },
        { "cachedName": "Minecraft", "cachedRequires": [{ "suggests": "3.3.1", "uid": "org.lwjgl3" }], "cachedVersion": "1.20.1", "important": true, "uid": "net.minecraft", "version": "1.20.1" },
        { "cachedName": "Forge", "cachedRequires": [{ "equals": "1.20.1", "uid": "net.minecraft" }], "cachedVersion": "47.4.0", "uid": "net.minecraftforge", "version": "47.4.0" }
    ],
    "formatVersion": 1
}"#;
    fs::write(instance_root.join("mmc-pack.json"), mmc_pack).map_err(|e| e.to_string())?;

    let instance_cfg = format!(
        "InstanceType=OneSix\nname=ERA CORE 2.0\niconKey=default\nOverrideMemory=true\nMaxMemAlloc={}\nMinMemAlloc=2048\n",
        ram_mb
    );
    fs::write(instance_root.join("instance.cfg"), instance_cfg).map_err(|e| e.to_string())?;
    Ok(game_dir)
}

fn inject_launcher_profile(mc_dir: &Path, ram_mb: u32) {
    let profiles_path = mc_dir.join("launcher_profiles.json");
    let profile_entry = format!(
        r#""eracore_2_0": {{
      "name": "ERA CORE 2.0",
      "type": "custom",
      "lastVersionId": "{}",
      "javaArgs": "-Xmx{}M -XX:+UnlockExperimentalVMOptions -XX:+UseG1GC"
    }}"#,
        FORGE_VERSION, ram_mb
    );

    if let Ok(content) = fs::read_to_string(&profiles_path) {
        if !content.contains("eracore_2_0") {
            if let Some(pos) = content.find("\"profiles\"") {
                if let Some(brace_pos) = content[pos..].find('{') {
                    let insert_idx = pos + brace_pos + 1;
                    let after = content[insert_idx..].trim_start();
                    let comma = if after.starts_with('}') { "" } else { "," };
                    let mut updated = String::new();
                    updated.push_str(&content[..insert_idx]);
                    updated.push_str("\n    ");
                    updated.push_str(&profile_entry);
                    updated.push_str(comma);
                    updated.push_str(&content[insert_idx..]);
                    let _ = fs::write(&profiles_path, updated);
                }
            }
        }
    } else {
        let fresh = format!("{{\n  \"profiles\": {{\n    {}\n  }}\n}}", profile_entry);
        let _ = fs::write(&profiles_path, fresh);
    }
}
fn run_installation(
    selected_dir: PathBuf,
    clean_mods: bool,
    overwrite_options: bool,
    ram_mb: u32,
    state: Arc<Mutex<SharedState>>,
) {
    if let Ok(mut s) = state.lock() {
        s.is_installing = true;
        s.done = false;
        s.logs.clear();
    }
    update_status(&state, 0.03, "Подготовка к установке...", Some("Начинаем проверку окружения..."));

    let result: Result<String, String> = (|| {
        let is_instance = is_instance_based_launcher(&selected_dir);
        let mc_dir: PathBuf;

        if is_instance {
            let instance_root = if selected_dir
                .file_name()
                .and_then(|n| n.to_str())
                .map(|s| s.eq_ignore_ascii_case("minecraft") || s.eq_ignore_ascii_case(".minecraft"))
                .unwrap_or(false)
            {
                selected_dir.parent().unwrap_or(&selected_dir).to_path_buf()
            } else {
                selected_dir.clone()
            };

            update_status(
                &state,
                0.15,
                "Настройка профиля Prism Launcher...",
                Some("Создаю изолированный инстанс ERA CORE 2.0 с Forge 47.4.0..."),
            );
            mc_dir = setup_prism_instance(&instance_root, ram_mb)?;
        } else {
            mc_dir = selected_dir.clone();
            fs::create_dir_all(&mc_dir).map_err(|e| format!("Не удалось создать папку игры: {}", e))?;

            let forge_dir = mc_dir.join("versions").join(FORGE_VERSION);
            if !forge_dir.exists() {
                update_status(
                    &state,
                    0.08,
                    "Загрузка ядра Forge 1.20.1...",
                    Some("Скачиваю официальный установщик Forge 47.4.0..."),
                );
                let temp_forge = std::env::temp_dir().join("forge-1.20.1-47.4.0-installer.jar");
                download_file(FORGE_INSTALLER_URL, &temp_forge, &state, 0.08, 0.35, "Загрузка Forge")?;

                inject_launcher_profile(&mc_dir, ram_mb);

                update_status(
                    &state,
                    0.38,
                    "Установка ядра Forge (10–20 сек)...",
                    Some("Устанавливаю библиотеки Forge 1.20.1..."),
                );
                let java_bin = if cfg!(target_os = "windows") { "javaw" } else { "java" };
                let status = Command::new(java_bin)
                    .args([
                        "-jar",
                        &temp_forge.to_string_lossy(),
                        "--installClient",
                        &mc_dir.to_string_lossy(),
                    ])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .map_err(|_| "Не найдена Java! Установите Java 17 с сайта adoptium.net.".to_string())?;

                let _ = fs::remove_file(&temp_forge);
                if !status.success() {
                    return Err("Не удалось установить Forge 1.20.1.".to_string());
                }
                update_status(&state, 0.42, "Forge 1.20.1 установлен", Some("Ядро Forge 47.4.0 успешно установлено!"));
            } else {
                inject_launcher_profile(&mc_dir, ram_mb);
                update_status(
                    &state,
                    0.42,
                    "Forge 1.20.1 уже установлен",
                    Some("Ядро Forge 47.4.0 обнаружено, пропускаю установку."),
                );
            }
        }

        let mods_dir = mc_dir.join("mods");
        fs::create_dir_all(&mods_dir).map_err(|e| e.to_string())?;
        if clean_mods {
            update_status(
                &state,
                0.46,
                "Очистка старых модов...",
                Some("Удаляю конфликтующие моды из папки mods..."),
            );
            if let Ok(entries) = fs::read_dir(&mods_dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.extension().and_then(|s| s.to_str()) == Some("jar") {
                        let _ = fs::remove_file(p);
                    }
                }
            }
        }

        let latest_tag = fetch_latest_tag().unwrap_or_else(|| "2.0.0".to_string());
        let zip_url = format!(
            concat!(
                "https://github",
                ".com/chudak-chelovek/eracore-modpack/releases/download/{}/client-modpack.zip"
            ),
            latest_tag
        );
        update_status(
            &state,
            0.50,
            "Скачивание сборки ERA CORE...",
            Some(&format!("Загружаю актуальный клиент версии {}...", latest_tag)),
        );
        let temp_zip = std::env::temp_dir().join("eracore-client-modpack.zip");
        download_file(&zip_url, &temp_zip, &state, 0.50, 0.85, "Загрузка сборки")?;

        update_status(
            &state,
            0.88,
            "Распаковка файлов сборки...",
            Some("Распаковываю моды, конфиги и раскладку клавиш..."),
        );
        let zip_file = File::open(&temp_zip).map_err(|e| e.to_string())?;
        let mut archive = ZipArchive::new(zip_file).map_err(|e| format!("Ошибка архива: {}", e))?;

        for i in 0..archive.len() {
            let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
            let raw_name = file.name().replace('\\', "/");
            if raw_name.eq_ignore_ascii_case("options.txt")
                && !overwrite_options
                && mc_dir.join("options.txt").exists()
            {
                continue;
            }
            let out_path = mc_dir.join(&raw_name);
            if file.is_dir() {
                fs::create_dir_all(&out_path).map_err(|e| e.to_string())?;
            } else {
                if let Some(parent) = out_path.parent() {
                    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                let mut outfile = File::create(&out_path).map_err(|e| e.to_string())?;
                io::copy(&mut file, &mut outfile).map_err(|e| e.to_string())?;
            }
        }
        let _ = fs::remove_file(&temp_zip);

        let vc_dir = mc_dir.join("config").join("voicechat");
        let _ = fs::create_dir_all(&vc_dir);
        let _ = fs::write(
            vc_dir.join("voicechat-client.toml"),
            "show_player_icons = false\nshow_hud_icons = false\n",
        );

        let _ = fs::write(mc_dir.join("eracore_version.txt"), &latest_tag);
        let _ = fs::write(
            mc_dir.join("SERVER_IP.txt"),
            format!("IP сервера: {}\nВерсия в лаунчере: ERA CORE 2.0 ({})\n", SERVER_IP, FORGE_VERSION),
        );

        update_status(
            &state,
            1.0,
            &format!("Сборка {} установлена и готова к игре!", latest_tag),
            Some("Установка полностью завершена! Профиль ERA CORE 2.0 добавлен в ваш лаунчер."),
        );
        Ok(latest_tag)
    })();

    if let Ok(mut s) = state.lock() {
        s.is_installing = false;
        match result {
            Ok(ver) => {
                s.done = true;
                s.installed_version = Some(ver);
            }
            Err(err) => {
                s.status_text = format!("Ошибка: {}", err);
                s.logs.push(format!("[ОШИБКА] {}", err));
            }
        }
    }
}
impl eframe::App for EraLauncherApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = egui::Color32::from_rgb(13, 14, 18);
        visuals.window_fill = egui::Color32::from_rgb(18, 20, 26);
        visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(26, 29, 38);
        visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(36, 41, 54);
        ctx.set_visuals(visuals);

        let (progress, status_text, logs, is_installing, done, installed_ver) = {
            let s = self.state.lock().unwrap();
            (
                s.progress,
                s.status_text.clone(),
                s.logs.clone(),
                s.is_installing,
                s.done,
                s.installed_version.clone(),
            )
        };

        egui::SidePanel::left("sirus_sidebar")
            .exact_width(185.0)
            .resizable(false)
            .frame(
                egui::Frame::none()
                    .fill(egui::Color32::from_rgb(18, 20, 26))
                    .inner_margin(16.0),
            )
            .show(ctx, |ui| {
                ui.add_space(4.0);
                ui.label(egui::RichText::new("ERA CORE").strong().size(22.0).color(egui::Color32::WHITE));
                ui.label(
                    egui::RichText::new("SEASON 2 // WARFARE")
                        .size(10.5)
                        .strong()
                        .color(egui::Color32::from_rgb(245, 158, 11)),
                );
                ui.add_space(20.0);

                let nav_items = [
                    (Tab::Home, "Главная"),
                    (Tab::Settings, "Настройки и путь"),
                    (Tab::Logs, "Журнал установки"),
                ];

                for (tab, label) in nav_items {
                    let selected = self.active_tab == tab;
                    let fill = if selected {
                        egui::Color32::from_rgb(245, 158, 11)
                    } else {
                        egui::Color32::TRANSPARENT
                    };
                    let text_color = if selected {
                        egui::Color32::from_rgb(15, 15, 18)
                    } else {
                        egui::Color32::from_rgb(200, 205, 215)
                    };

                    let btn = egui::Button::new(egui::RichText::new(label).strong().size(13.5).color(text_color))
                        .fill(fill)
                        .min_size(egui::vec2(152.0, 34.0))
                        .rounding(6.0);

                    if ui.add(btn).clicked() {
                        self.active_tab = tab;
                    }
                    ui.add_space(6.0);
                }

                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    ui.label(egui::RichText::new("Forge 1.20.1 (47.4.0)").size(11.0).color(egui::Color32::GRAY));
                    ui.label(
                        egui::RichText::new(SERVER_IP)
                            .monospace()
                            .size(11.0)
                            .color(egui::Color32::from_rgb(16, 185, 129)),
                    );
                    ui.add_space(4.0);
                    if ui
                        .link(
                            egui::RichText::new("Открыть сайт era-core.online")
                                .size(11.5)
                                .color(egui::Color32::from_rgb(96, 165, 250)),
                        )
                        .clicked()
                    {
                        ctx.open_url(egui::OpenUrl::new_tab(SITE_URL));
                    }
                });
            });

        egui::TopBottomPanel::bottom("sirus_footer")
            .exact_height(88.0)
            .frame(
                egui::Frame::none()
                    .fill(egui::Color32::from_rgb(16, 18, 23))
                    .inner_margin(16.0),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(440.0);
                        ui.label(
                            egui::RichText::new(&status_text)
                                .size(12.5)
                                .color(egui::Color32::from_rgb(225, 230, 240)),
                        );
                        ui.add_space(6.0);
                        let bar = egui::ProgressBar::new(progress)
                            .fill(egui::Color32::from_rgb(245, 158, 11))
                            .desired_height(14.0)
                            .rounding(4.0)
                            .show_percentage();
                        ui.add(bar);
                    });

                    ui.add_space(16.0);

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (btn_label, btn_color) = if is_installing {
                            ("ЗАГРУЗКА...", egui::Color32::from_rgb(100, 105, 115))
                        } else if done {
                            ("ОБНОВИТЬ", egui::Color32::from_rgb(37, 99, 235))
                        } else {
                            ("УСТАНОВИТЬ", egui::Color32::from_rgb(16, 185, 129))
                        };

                        let main_btn = egui::Button::new(
                            egui::RichText::new(btn_label)
                                .strong()
                                .size(15.0)
                                .color(egui::Color32::WHITE),
                        )
                        .fill(btn_color)
                        .min_size(egui::vec2(175.0, 48.0))
                        .rounding(8.0);

                        if ui.add_enabled(!is_installing, main_btn).clicked() {
                            let target_dir = if self.use_custom_path {
                                PathBuf::from(self.custom_path.trim())
                            } else {
                                self.launchers[self.selected_launcher_idx].game_dir.clone()
                            };
                            let clean = self.clean_mods;
                            let opts = self.overwrite_options;
                            let ram = self.ram_mb;
                            let st = Arc::clone(&self.state);
                            thread::spawn(move || run_installation(target_dir, clean, opts, ram, st));
                        }
                    });
                });
            });
        
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(egui::Color32::from_rgb(13, 14, 18))
                    .inner_margin(20.0),
            )
            .show(ctx, |ui| match self.active_tab {
                Tab::Home => {
                    egui::Frame::none()
                        .fill(egui::Color32::from_rgb(22, 25, 34))
                        .rounding(10.0)
                        .inner_margin(16.0)
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new("ТЕХНО-МИЛИТАРИ ВЫЖИВАНИЕ С ЭВОЛЮЦИЕЙ МИРА")
                                    .strong()
                                    .size(15.5)
                                    .color(egui::Color32::WHITE),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                egui::RichText::new(
                                    "Superb Warfare • Create • Lost Cities • Epic Fight • Кровавая Луна • Тактическая карта",
                                )
                                .size(12.0)
                                .color(egui::Color32::from_rgb(160, 170, 185)),
                            );
                        });

                    ui.add_space(14.0);
                    ui.label(
                        egui::RichText::new("Выберите ваш лаунчер Minecraft:")
                            .strong()
                            .size(13.5)
                            .color(egui::Color32::WHITE),
                    );
                    ui.add_space(6.0);

                    egui::Frame::none()
                        .fill(egui::Color32::from_rgb(20, 22, 29))
                        .rounding(8.0)
                        .inner_margin(12.0)
                        .show(ui, |ui| {
                            for (idx, item) in self.launchers.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    let selected = !self.use_custom_path && self.selected_launcher_idx == idx;
                                    if ui
                                        .radio(selected, egui::RichText::new(&item.name).strong().size(13.0))
                                        .clicked()
                                    {
                                        self.use_custom_path = false;
                                        self.selected_launcher_idx = idx;
                                    }
                                    ui.label(
                                        egui::RichText::new(format!("({})", item.game_dir.to_string_lossy()))
                                            .size(11.0)
                                            .color(egui::Color32::GRAY),
                                    );
                                });
                            }

                            ui.horizontal(|ui| {
                                if ui
                                    .radio(self.use_custom_path, egui::RichText::new("Указать папку вручную").size(13.0))
                                    .clicked()
                                {
                                    self.use_custom_path = true;
                                }
                                if self.use_custom_path {
                                    ui.add(egui::TextEdit::singleline(&mut self.custom_path).desired_width(250.0));
                                    if ui.button("Обзор...").clicked() {
                                        if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                                            self.custom_path = folder.to_string_lossy().to_string();
                                        }
                                    }
                                }
                            });
                        });

                    ui.add_space(14.0);

                    if done {
                        egui::Frame::none()
                            .fill(egui::Color32::from_rgb(16, 42, 34))
                            .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(16, 185, 129)))
                            .rounding(8.0)
                            .inner_margin(14.0)
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "✔ Сборка {} готова! Выберите профиль «ERA CORE 2.0» в лаунчере.",
                                                installed_ver.as_deref().unwrap_or("2.0.0")
                                            ))
                                            .strong()
                                            .size(13.0)
                                            .color(egui::Color32::from_rgb(52, 211, 153)),
                                        );
                                        ui.label(
                                            egui::RichText::new(
                                                "Адрес сервера уже добавлен в сетевую игру. Убедитесь, что в лаунчере выделено от 4 ГБ ОЗУ.",
                                            )
                                            .size(11.5)
                                            .color(egui::Color32::from_rgb(200, 230, 220)),
                                        );
                                    });

                                    if !self.use_custom_path {
                                        if let Some(exe) = &self.launchers[self.selected_launcher_idx].exe_path {
                                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                if ui
                                                    .button(egui::RichText::new("Запустить лаунчер ▶").strong())
                                                    .clicked()
                                                {
                                                    let _ = Command::new(exe).spawn();
                                                }
                                            });
                                        }
                                    }
                                });
                            });
                    }
                }

                Tab::Settings => {
                    ui.label(
                        egui::RichText::new("Параметры установки клиента")
                            .strong()
                            .size(16.0)
                            .color(egui::Color32::WHITE),
                    );
                    ui.add_space(12.0);

                    ui.checkbox(
                        &mut self.clean_mods,
                        "Очищать папку mods перед установкой (убирает конфликты со старыми модами)",
                    );
                    ui.add_space(6.0);
                    ui.checkbox(
                        &mut self.overwrite_options,
                        "Применять оптимальную раскладку клавиш сборки (options.txt)",
                    );
                    ui.add_space(14.0);

                    ui.horizontal(|ui| {
                        ui.label("Выделение оперативной памяти для профиля ERA CORE 2.0 (МБ):");
                        ui.add(egui::Slider::new(&mut self.ram_mb, 3072..=12288).step_by(512.0));
                    });
                }

                Tab::Logs => {
                    ui.label(
                        egui::RichText::new("Технический журнал установки")
                            .strong()
                            .size(16.0)
                            .color(egui::Color32::WHITE),
                    );
                    ui.add_space(8.0);
                    egui::Frame::none()
                        .fill(egui::Color32::from_rgb(18, 20, 26))
                        .rounding(8.0)
                        .inner_margin(12.0)
                        .show(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .max_height(280.0)
                                .stick_to_bottom(true)
                                .show(ui, |ui| {
                                    for line in &logs {
                                        ui.label(
                                            egui::RichText::new(line)
                                                .monospace()
                                                .size(11.5)
                                                .color(egui::Color32::from_rgb(16, 185, 129)),
                                        );
                                    }
                                });
                        });
                }
            });

        if is_installing {
            ctx.request_repaint();
        }
    }
}

fn main() -> eframe::Result<()> {
    let app = EraLauncherApp::default();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(egui::vec2(860.0, 500.0))
            .with_resizable(false),
        ..Default::default()
    };

    eframe::run_native(APP_TITLE, options, Box::new(|_cc| Ok(Box::new(app))))
}
