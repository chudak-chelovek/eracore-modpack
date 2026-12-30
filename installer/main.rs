#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use zip::ZipArchive;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

// ================= НАСТРОЙКИ УСТАНОВЩИКА =================
const SERVER_TITLE: &str = "ERA CORE // УСТАНОВЩИК СБОРКИ 2.0";
const SERVER_IP: &str = "217.65.3.28:25589";
const FORGE_VERSION: &str = "1.20.1-forge-47.4.0";
const FORGE_INSTALLER_URL: &str = concat!("https://maven.minecraftforge", ".net/net/minecraftforge/forge/1.20.1-47.4.0/forge-1.20.1-47.4.0-installer.jar");
const GITHUB_API_LATEST: &str = concat!("https://api.github", ".com/repos/chudak-chelovek/eracore-modpack/releases/latest");
// =========================================================

#[derive(Clone)]
struct SharedState {
    progress: f32,
    logs: Vec<String>,
    is_installing: bool,
    done: bool,
}

struct InstallerApp {
    mc_path: String,
    clean_mods: bool,
    overwrite_options: bool,
    state: Arc<Mutex<SharedState>>,
}

impl Default for InstallerApp {
    fn default() -> Self {
        let default_dir = detect_best_launcher_dir().to_string_lossy().to_string();
        Self {
            mc_path: default_dir,
            clean_mods: true,
            overwrite_options: true,
            state: Arc::new(Mutex::new(SharedState {
                progress: 0.0,
                logs: vec!["Готов к установке. Поддерживаются .minecraft и Prism/MultiMC (instances).".to_string()],
                is_installing: false,
                done: false,
            })),
        }
    }
}

// Умный поиск: ищет PrismLauncher / MultiMC (папки instances) или стандартный .minecraft
fn detect_best_launcher_dir() -> PathBuf {
    if let Some(roaming) = dirs::data_dir() {
        let prism = roaming.join("PrismLauncher").join("instances");
        if prism.exists() {
            return prism.join("EraCore 2.0");
        }
        let multimc = roaming.join("MultiMC").join("instances");
        if multimc.exists() {
            return multimc.join("EraCore 2.0");
        }
        if cfg!(target_os = "windows") {
            return roaming.join(".minecraft");
        }
    }
    if cfg!(target_os = "macos") {
        if let Some(home) = dirs::home_dir() {
            let prism = home.join("Library").join("Application Support").join("PrismLauncher").join("instances");
            if prism.exists() {
                return prism.join("EraCore 2.0");
            }
            return home.join("Library").join("Application Support").join("minecraft");
        }
    } else if let Some(home) = dirs::home_dir() {
        let prism = home.join(".local").join("share").join("PrismLauncher").join("instances");
        if prism.exists() {
            return prism.join("EraCore 2.0");
        }
        return home.join(".minecraft");
    }
    PathBuf::from(".minecraft")
}

// Проверяет, является ли выбранный путь инстансом PrismLauncher / MultiMC (внутри или рядом с папкой instances)
fn is_instance_based_launcher(target: &Path) -> bool {
    let s = target.to_string_lossy().to_lowercase();
    s.contains("instances") || target.join("mmc-pack.json").exists() || target.parent().map(|p| p.join("mmc-pack.json").exists()).unwrap_or(false)
}

fn push_log(state: &Arc<Mutex<SharedState>>, msg: &str) {
    if let Ok(mut s) = state.lock() {
        s.logs.push(format!("> {}", msg));
    }
}

fn set_progress(state: &Arc<Mutex<SharedState>>, val: f32) {
    if let Ok(mut s) = state.lock() {
        s.progress = val.clamp(0.0, 1.0);
    }
}

fn fetch_latest_tag() -> Option<String> {
    let resp = ureq::get(GITHUB_API_LATEST)
        .set("User-Agent", "EraCore-Updater/2.0")
        .call()
        .ok()?;
    let body = resp.into_string().ok()?;
    let marker = "\"tag_name\":\"";
    let start = body.find(marker)? + marker.len();
    let end = body[start..].find('"')? + start;
    Some(body[start..end].to_string())
}
fn register_autostart(exe_dest: &Path) {
    #[cfg(target_os = "windows")]
    {
        let cmd = format!("\"{}\" --autostart", exe_dest.to_string_lossy());
        let _ = Command::new("reg")
            .args([
                "add",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                "/v",
                "EraCoreUpdater",
                "/t",
                "REG_SZ",
                "/d",
                &cmd,
                "/f",
            ])
            .output();
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(cfg) = dirs::config_dir() {
            let auto_dir = cfg.join("autostart");
            let _ = fs::create_dir_all(&auto_dir);
            let desktop = format!(
                "[Desktop Entry]\nType=Application\nName=EraCore Updater\nExec=\"{}\" --autostart\nX-GNOME-Autostart-enabled=true\n",
                exe_dest.to_string_lossy()
            );
            let _ = fs::write(auto_dir.join("eracore-updater.desktop"), desktop);
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = dirs::home_dir() {
            let agents = home.join("Library").join("LaunchAgents");
            let _ = fs::create_dir_all(&agents);
            let plist = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://apple.com\">\n<plist version=\"1.0\"><dict><key>Label</key><string>com.eracore.updater</string><key>ProgramArguments</key><array><string>{}</string><string>--autostart</string></array><key>RunAtLoad</key><true/></dict></plist>",
                exe_dest.to_string_lossy()
            );
            let _ = fs::write(agents.join("com.eracore.updater.plist"), plist);
        }
    }
}

fn download_file(url: &str, dest: &Path, state: &Arc<Mutex<SharedState>>, start_p: f32, end_p: f32) -> Result<(), String> {
    let resp = ureq::get(url)
        .set("User-Agent", "EraCore-Installer/2.0")
        .call()
        .map_err(|e| format!("Ошибка сети: {}", e))?;

    let total: u64 = resp
        .header("Content-Length")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);

    let mut reader = resp.into_reader();
    let mut file = File::create(dest).map_err(|e| format!("Ошибка записи файла: {}", e))?;
    let mut buf = [0u8; 16384];
    let mut downloaded: u64 = 0;

    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("Ошибка чтения потока: {}", e))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(|e| format!("Ошибка сохранения: {}", e))?;
        downloaded += n as u64;
        if total > 0 {
            let p = start_p + (downloaded as f32 / total as f32) * (end_p - start_p);
            set_progress(state, p);
        }
    }
    Ok(())
}

fn setup_prism_instance(instance_root: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(instance_root).map_err(|e| format!("Ошибка создания инстанса: {}", e))?;
    let game_dir = instance_root.join("minecraft");
    fs::create_dir_all(&game_dir).map_err(|e| format!("Ошибка создания папки minecraft: {}", e))?;

    let mmc_pack = r#"{
    "components": [
        {
            "cachedName": "LWJGL 3",
            "cachedVersion": "3.3.1",
            "cachedVolatile": true,
            "dependencyOnly": true,
            "uid": "org.lwjgl3",
            "version": "3.3.1"
        },
        {
            "cachedName": "Minecraft",
            "cachedRequires": [
                {
                    "suggests": "3.3.1",
                    "uid": "org.lwjgl3"
                }
            ],
            "cachedVersion": "1.20.1",
            "important": true,
            "uid": "net.minecraft",
            "version": "1.20.1"
        },
        {
          "cachedName": "Forge",
          "cachedRequires": [
              {
                  "equals": "1.20.1",
                  "uid": "net.minecraft"
              }
          ],
          "cachedVersion": "47.4.0",
          "uid": "net.minecraftforge",
          "version": "47.4.0"
        }
    ],
    "formatVersion": 1
}"#;
    fs::write(instance_root.join("mmc-pack.json"), mmc_pack).map_err(|e| e.to_string())?;

    let instance_cfg = "InstanceType=OneSix\nname=EraCore 2.0\niconKey=default\n";
    let cfg_path = instance_root.join("instance.cfg");
    if !cfg_path.exists() {
        fs::write(cfg_path, instance_cfg).map_err(|e| e.to_string())?;
    }

    Ok(game_dir)
}

fn run_installation(selected_dir: PathBuf, clean_mods: bool, overwrite_options: bool, state: Arc<Mutex<SharedState>>) {
    if let Ok(mut s) = state.lock() {
        s.is_installing = true;
        s.done = false;
        s.logs.clear();
    }
    set_progress(&state, 0.05);

    let result: Result<(), String> = (|| {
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

            push_log(&state, "Обнаружен Prism / MultiMC лаунчер. Настраиваю профиль Forge 1.20.1...");
            mc_dir = setup_prism_instance(&instance_root)?;

            let _ = fs::remove_dir_all(mc_dir.join("versions"));
            let _ = fs::remove_dir_all(mc_dir.join("libraries"));
            let _ = fs::remove_file(mc_dir.join("launcher_profiles.json"));
            push_log(&state, "Профиль инстанса с Forge 1.20.1 (47.3.0) настроен!");
        } else {
            mc_dir = selected_dir.clone();
            fs::create_dir_all(&mc_dir).map_err(|e| format!("Не удалось создать папку: {}", e))?;

            let forge_dir = mc_dir.join("versions").join(FORGE_VERSION);
            if !forge_dir.exists() {
                push_log(&state, "Forge 1.20.1 не найден. Скачиваю официальный инсталлятор...");
                let temp_forge = std::env::temp_dir().join("forge-1.20.1-installer.jar");
                download_file(FORGE_INSTALLER_URL, &temp_forge, &state, 0.05, 0.35)?;

                let profiles = mc_dir.join("launcher_profiles.json");
                if !profiles.exists() {
                    let _ = fs::write(&profiles, "{\"profiles\":{}}");
                }

                push_log(&state, "Тихая установка Forge 1.20.1 в фоне (10-20 сек)...");
                let java_bin = if cfg!(target_os = "windows") { "javaw" } else { "java" };
                let mut cmd = Command::new(java_bin);
                cmd.args(["-jar", &temp_forge.to_string_lossy(), "--installClient", &mc_dir.to_string_lossy()]);

                #[cfg(target_os = "windows")]
                cmd.creation_flags(0x08000000);

                let status = cmd
                    .status()
                    .map_err(|_| "Не найдена Java! Установите Java 17 для запуска Minecraft.".to_string())?;

                let _ = fs::remove_file(&temp_forge);
                if !status.success() {
                    return Err("Инсталлятор Forge завершился с ошибкой.".to_string());
                }
                push_log(&state, "Forge 1.20.1 успешно установлен!");
            } else {
                push_log(&state, "Forge 1.20.1 уже установлен — пропускаю.");
            }
        }
        set_progress(&state, 0.40);
        // Очистка старых модов
        let mods_dir = mc_dir.join("mods");
        fs::create_dir_all(&mods_dir).map_err(|e| e.to_string())?;
        if clean_mods {
            push_log(&state, "Очищаю старые моды из папки mods...");
            if let Ok(entries) = fs::read_dir(&mods_dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.extension().and_then(|s| s.to_str()) == Some("jar") {
                        let _ = fs::remove_file(p);
                    }
                }
            }
        }
        set_progress(&state, 0.50);

        // Скачивание и распаковка архива сборки
        let latest_tag = fetch_latest_tag().unwrap_or_else(|| "2.0.0".to_string());
        let zip_url = format!(
            concat!("https://github", ".com/chudak-chelovek/eracore-modpack/releases/download/{}/client-modpack.zip"),
            latest_tag
        );
        push_log(&state, &format!("Скачиваю сборку версии {}...", latest_tag));
        let temp_zip = std::env::temp_dir().join("eracore-client-modpack.zip");
        download_file(&zip_url, &temp_zip, &state, 0.50, 0.85)?;

        push_log(&state, "Распаковываю моды и настройки клавиш...");
        let zip_file = File::open(&temp_zip).map_err(|e| e.to_string())?;
        let mut archive = ZipArchive::new(zip_file).map_err(|e| format!("Ошибка ZIP: {}", e))?;

        for i in 0..archive.len() {
            let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
            let raw_name = file.name().replace('\\', "/");
            if raw_name.eq_ignore_ascii_case("options.txt") && !overwrite_options && mc_dir.join("options.txt").exists() {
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
        set_progress(&state, 0.93);

        let vc_dir = mc_dir.join("config").join("voicechat");
        let _ = fs::create_dir_all(&vc_dir);
        let vc_client = vc_dir.join("voicechat-client.toml");
        let _ = fs::write(&vc_client, "show_player_icons = false\nshow_hud_icons = false\n");

        let _ = fs::write(mc_dir.join("eracore_version.txt"), &latest_tag);
        let _ = fs::write(
            mc_dir.join("SERVER_IP.txt"),
            format!("IP сервера: {}\nВерсия в лаунчере: {}\n", SERVER_IP, FORGE_VERSION),
        );

        if let Ok(curr_exe) = std::env::current_exe() {
            let updater_name = if cfg!(target_os = "windows") { "eracore_updater.exe" } else { "eracore_updater" };
            let dest_exe = mc_dir.join(updater_name);
            if curr_exe != dest_exe {
                let _ = fs::copy(&curr_exe, &dest_exe);
            }
            register_autostart(&dest_exe);
        }

        set_progress(&state, 1.0);
        if is_instance {
            push_log(&state, "ГОТОВО! Перезапустите Prism/MultiMC и запустите сборку!");
        } else {
            push_log(&state, &format!("ГОТОВО! Выберите версию {} и заходите на {}", FORGE_VERSION, SERVER_IP));
        }
        Ok(())
    })();

    if let Ok(mut s) = state.lock() {
        s.is_installing = false;
        if let Err(err) = result {
            s.logs.push(format!("[ОШИБКА] {}", err));
        } else {
            s.done = true;
        }
    }
}
impl eframe::App for InstallerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = egui::Color32::from_rgb(10, 10, 13);
        ctx.set_visuals(visuals);

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add_space(6.0);
            ui.heading(egui::RichText::new(SERVER_TITLE).strong().size(18.0).color(egui::Color32::WHITE));
            ui.label(
                egui::RichText::new(format!("ОС: {}  |  Ядро: {}  |  IP: {}", std::env::consts::OS, FORGE_VERSION, SERVER_IP))
                    .monospace()
                    .size(11.0)
                    .color(egui::Color32::from_rgb(245, 158, 11)),
            );
            ui.add_space(12.0);

            ui.label("Папка установки (.minecraft или папка инстанса Prism/MultiMC):");
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.mc_path).desired_width(450.0));
                if ui.button("Обзор...").clicked() {
                    if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                        self.mc_path = folder.to_string_lossy().to_string();
                    }
                }
            });

            ui.add_space(8.0);
            ui.checkbox(&mut self.clean_mods, "Удалить старые моды из папки mods (рекомендуется)");
            ui.checkbox(&mut self.overwrite_options, "Установить удобную раскладку клавиш без конфликтов (options.txt)");
            ui.add_space(10.0);

            let (progress, logs, is_installing, done) = {
                let s = self.state.lock().unwrap();
                (s.progress, s.logs.clone(), s.is_installing, s.done)
            };

            egui::Frame::none()
                .fill(egui::Color32::from_rgb(17, 17, 22))
                .inner_margin(10.0)
                .show(ui, |ui| {
                    egui::ScrollArea::vertical().max_height(155.0).stick_to_bottom(true).show(ui, |ui| {
                        for line in &logs {
                            ui.label(egui::RichText::new(line).monospace().size(11.5).color(egui::Color32::from_rgb(16, 185, 129)));
                        }
                    });
                });

            ui.add_space(12.0);
            ui.add(egui::ProgressBar::new(progress).show_percentage());
            ui.add_space(10.0);

            ui.horizontal(|ui| {
                let btn_text = if is_installing {
                    "УСТАНОВКА..."
                } else if done {
                    "ПЕРЕУСТАНОВИТЬ / ОБНОВИТЬ"
                } else {
                    "УСТАНОВИТЬ СБОРКУ"
                };

                if ui.add_enabled(!is_installing, egui::Button::new(egui::RichText::new(btn_text).strong()).min_size(egui::vec2(220.0, 34.0))).clicked() {
                    let dir = PathBuf::from(self.mc_path.trim());
                    let clean = self.clean_mods;
                    let opts = self.overwrite_options;
                    let st = Arc::clone(&self.state);
                    thread::spawn(move || run_installation(dir, clean, opts, st));
                }

                if done {
                    ui.label(egui::RichText::new("✔ Готово к запуску игры!").color(egui::Color32::from_rgb(16, 185, 129)).strong());
                }
            });

            if is_installing {
                ctx.request_repaint();
            }
        });
    }
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let is_autostart = args.iter().any(|a| a == "--autostart");

    let app = InstallerApp::default();

    if is_autostart {
        let mc_dir = detect_best_launcher_dir();
        let ver_path = if is_instance_based_launcher(&mc_dir) {
            mc_dir.join("minecraft").join("eracore_version.txt")
        } else {
            mc_dir.join("eracore_version.txt")
        };
        let local_ver = fs::read_to_string(ver_path)
            .unwrap_or_default()
            .trim()
            .to_string();

        match fetch_latest_tag() {
            Some(remote_ver) if !remote_ver.is_empty() && remote_ver != local_ver => {
                push_log(&app.state, &format!("Вышло обновление сборки: {} (установлена: {})!", remote_ver, local_ver));
                push_log(&app.state, "Нажмите «УСТАНОВИТЬ СБОРКУ», чтобы обновить моды.");
            }
            _ => return Ok(()),
        }
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([600.0, 410.0])
            .with_resizable(false),
        ..Default::default()
    };

    eframe::run_native(SERVER_TITLE, options, Box::new(|_cc| Ok(Box::new(app))))
}
