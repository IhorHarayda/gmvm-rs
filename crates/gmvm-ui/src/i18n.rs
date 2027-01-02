//! Internationalization for `gmvm-ui`: English (default) and Ukrainian.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    #[default]
    En,
    Uk,
}

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Uk => "uk",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Uk => "Українська",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::En => Self::Uk,
            Self::Uk => Self::En,
        }
    }
}

/// Complete localized string table for a given language.
pub struct Strings {
    pub app_title: &'static str,
    pub overlay_title: &'static str,
    pub subtitle_stable: &'static str,
    pub nav_library: &'static str,
    pub nav_tools: &'static str,
    pub nav_hotkeys: &'static str,
    pub nav_settings: &'static str,
    pub nav_help: &'static str,
    pub nav_about: &'static str,

    // Smart open / library
    pub open_game_btn: &'static str,
    pub open_folder_btn: &'static str,
    pub smart_open_hint: &'static str,
    pub drop_hint: &'static str,
    pub drop_active: &'static str,
    pub recent_games: &'static str,
    pub no_recent_games: &'static str,
    pub launch_btn: &'static str,
    pub remove_btn: &'static str,
    pub scale_label: &'static str,
    pub scale_auto: &'static str,
    pub fullscreen_label: &'static str,
    pub volume_label: &'static str,
    pub extra_args_label: &'static str,
    pub launch_options: &'static str,
    pub active_session: &'static str,
    pub current_room: &'static str,
    pub close_overlay: &'static str,
    pub filter_placeholder: &'static str,

    // Tools
    pub tool_decompiler: &'static str,
    pub tool_saves: &'static str,
    pub tool_serve: &'static str,
    pub tool_pack_zip: &'static str,
    pub tool_gmpk: &'static str,
    pub browse_btn: &'static str,
    pub run_btn: &'static str,
    pub cancel_btn: &'static str,
    pub working_label: &'static str,
    pub output_log: &'static str,
    pub clear_log: &'static str,

    // Decompiler
    pub dec_input_label: &'static str,
    pub dec_output_label: &'static str,
    pub dec_target_label: &'static str,
    pub dec_mus_label: &'static str,
    pub dec_name_label: &'static str,
    pub dec_start_btn: &'static str,

    // Saves
    pub sav_mode_label: &'static str,
    pub sav_mode_to_pc: &'static str,
    pub sav_mode_to_web: &'static str,
    pub sav_input_label: &'static str,
    pub sav_output_label: &'static str,
    pub sav_game_label: &'static str,
    pub sav_policy_label: &'static str,
    pub sav_policy_skip: &'static str,
    pub sav_policy_overwrite: &'static str,
    pub sav_convert_btn: &'static str,
    pub sav_list_btn: &'static str,

    // Web server
    pub srv_game_label: &'static str,
    pub srv_host_label: &'static str,
    pub srv_port_label: &'static str,
    pub srv_start_btn: &'static str,
    pub srv_running: &'static str,

    // ZIP Pack
    pub zip_input_label: &'static str,
    pub zip_output_label: &'static str,
    pub zip_pack_btn: &'static str,

    // Native GMPK
    pub gmpk_mode_pack: &'static str,
    pub gmpk_mode_inspect: &'static str,
    pub gmpk_mode_verify: &'static str,
    pub gmpk_mode_extract: &'static str,
    pub gmpk_input_dir: &'static str,
    pub gmpk_archive_path: &'static str,
    pub gmpk_extract_dir: &'static str,
    pub gmpk_codec_label: &'static str,
    pub gmpk_chunk_label: &'static str,
    pub gmpk_start_btn: &'static str,

    // Hotkeys
    pub hotkeys_title: &'static str,
    pub hotkeys_hint: &'static str,
    pub hk_toggle_menu: &'static str,
    pub hk_pause: &'static str,
    pub hk_toggle_fps: &'static str,
    pub hk_toggle_mute: &'static str,
    pub hk_fullscreen: &'static str,
    pub hk_screenshot: &'static str,
    pub hk_fast_forward: &'static str,
    pub hk_save_btn: &'static str,
    pub hk_reset_btn: &'static str,
    pub hk_saved_toast: &'static str,

    // Settings
    pub settings_title: &'static str,
    pub language_label: &'static str,
    pub language_desc: &'static str,
    pub defaults_section: &'static str,
    pub ui_section: &'static str,
    pub theme_label: &'static str,
    pub theme_crimson: &'static str,
    pub theme_ocean: &'static str,
    pub theme_emerald: &'static str,
    pub theme_amethyst: &'static str,
    pub theme_amoled: &'static str,
    pub overscroll_label: &'static str,
    pub overscroll_desc: &'static str,

    // Help & About
    pub help_title: &'static str,
    pub help_body: &'static str,
    pub about_title: &'static str,
    pub about_desc: &'static str,
    pub about_license: &'static str,
    pub about_compat: &'static str,
}

pub const EN: Strings = Strings {
    app_title: "gmvm-rs",
    overlay_title: "gmvm-rs Overlay",
    subtitle_stable: "v27.2 • Major Release",
    nav_library: "Library",
    nav_tools: "Tools",
    nav_hotkeys: "Hotkeys",
    nav_settings: "Settings",
    nav_help: "Help",
    nav_about: "About",

    open_game_btn: "Open Game / Archive",
    open_folder_btn: "Open Folder",
    smart_open_hint: "Auto-detects data.win, game.unx, game.ios, game.droid, .gmpk, .zip, or a game folder",
    drop_hint: "Drop a game file, .gmpk, .zip, or folder anywhere",
    drop_active: "Release to open with gmvm-rs",
    recent_games: "Recent Games",
    no_recent_games: "No games yet. Click Open Game / Archive or drop a game folder here.",
    launch_btn: "Play",
    remove_btn: "Remove",
    scale_label: "Window scale",
    scale_auto: "Auto",
    fullscreen_label: "Start in fullscreen",
    volume_label: "Volume",
    extra_args_label: "Extra game arguments",
    launch_options: "Launch Options",
    active_session: "Active Session",
    current_room: "Room",
    close_overlay: "Close (F1 / Esc)",
    filter_placeholder: "Search library...",

    tool_decompiler: "Decompiler",
    tool_saves: "Saves",
    tool_serve: "Web Server",
    tool_pack_zip: "ZIP Pack",
    tool_gmpk: "GMPK",
    browse_btn: "Browse",
    run_btn: "Run",
    cancel_btn: "Cancel",
    working_label: "Working...",
    output_log: "Output",
    clear_log: "Clear",

    dec_input_label: "Game archive (data.win / game.unx)",
    dec_output_label: "Output project folder",
    dec_target_label: "Target platform",
    dec_mus_label: "External mus/ folder (optional)",
    dec_name_label: "Project name (optional)",
    dec_start_btn: "Decompile to GMS2 Project",

    sav_mode_label: "Direction",
    sav_mode_to_pc: "Web JSON -> PC saves",
    sav_mode_to_web: "PC saves -> Web JSON",
    sav_input_label: "Input file or folder",
    sav_output_label: "Output path (optional)",
    sav_game_label: "Game namespace (optional)",
    sav_policy_label: "Existing files",
    sav_policy_skip: "Skip existing",
    sav_policy_overwrite: "Overwrite",
    sav_convert_btn: "Convert Saves",
    sav_list_btn: "List PC Saves",

    srv_game_label: "Game folder or data.win",
    srv_host_label: "Bind address",
    srv_port_label: "Port",
    srv_start_btn: "Start Web Server",
    srv_running: "Web server is running in background",

    zip_input_label: "Game folder",
    zip_output_label: "Output .zip file",
    zip_pack_btn: "Pack Web ZIP",

    gmpk_mode_pack: "Pack",
    gmpk_mode_inspect: "Inspect",
    gmpk_mode_verify: "Verify",
    gmpk_mode_extract: "Extract",
    gmpk_input_dir: "Game directory",
    gmpk_archive_path: "GMPK archive (.gmpk)",
    gmpk_extract_dir: "Extract destination folder",
    gmpk_codec_label: "Compression codec",
    gmpk_chunk_label: "Chunk size",
    gmpk_start_btn: "Execute GMPK Task",

    hotkeys_title: "Runtime Hotkeys",
    hotkeys_hint: "Changes save to ~/.config/gmvm/hotkeys.json and reload live in running games.",
    hk_toggle_menu: "Toggle Overlay",
    hk_pause: "Pause / Resume",
    hk_toggle_fps: "FPS / Speed HUD",
    hk_toggle_mute: "Mute / Unmute",
    hk_fullscreen: "Fullscreen",
    hk_screenshot: "Screenshot (PNG)",
    hk_fast_forward: "Fast-Forward (hold)",
    hk_save_btn: "Save Hotkeys",
    hk_reset_btn: "Reset Defaults",
    hk_saved_toast: "Hotkeys saved!",

    settings_title: "Settings",
    language_label: "Interface language",
    language_desc: "Default is English. Switches immediately without restart.",
    defaults_section: "Default Launch Settings",
    ui_section: "Interface & Motion",
    theme_label: "Color Theme",
    theme_crimson: "Crimson Red",
    theme_ocean: "Ocean Blue",
    theme_emerald: "Emerald",
    theme_amethyst: "Amethyst",
    theme_amoled: "AMOLED Black",
    overscroll_label: "Android 12+ Stretch Overscroll",
    overscroll_desc: "Elastic stretch physics when scrolling past the edge of a list.",

    help_title: "Quick Help",
    help_body: "Controls & Shortcuts:\n\
• Arrow keys / WASD — Move\n\
• Z / Enter — Confirm / Interact\n\
• X / Shift — Cancel / Run\n\
• C / Ctrl — Menu\n\
• F1 — Open / close this overlay\n\
• F2 — Pause / resume game\n\
• F3 — Toggle FPS & speed HUD\n\
• F8 — Mute / unmute audio\n\
• F11 — Toggle fullscreen\n\
• F12 — Save PNG screenshot\n\
• Tab (hold) — 4x fast-forward\n\n\
Smart Game Detection:\n\
Pick any data.win, game.unx, game.ios, game.droid, .gmpk archive, .zip bundle, or game folder — gmvm-rs detects it automatically.",

    about_title: "About gmvm-rs",
    about_desc: "A clean, fast Rust runtime, GML decompiler, and toolset for GameMaker VM archives with a native Material Design 3 egui interface.",
    about_license: "License: GNU General Public License v3.0 (GPL-3.0-or-later)",
    about_compat: "Compatibility: DELTARUNE Chapters 1–5 playable end-to-end • Chapter 6 waiting release",
};

pub const UK: Strings = Strings {
    app_title: "gmvm-rs",
    overlay_title: "gmvm-rs Оверлей",
    subtitle_stable: "v27.2 • Великий реліз",
    nav_library: "Бібліотека",
    nav_tools: "Інструменти",
    nav_hotkeys: "Клавіші",
    nav_settings: "Налаштування",
    nav_help: "Довідка",
    nav_about: "Про gmvm",

    open_game_btn: "Відкрити гру / архів",
    open_folder_btn: "Відкрити папку",
    smart_open_hint: "Автоматично розпізнає data.win, game.unx, game.ios, game.droid, .gmpk, .zip або папку гри",
    drop_hint: "Перетягни файл гри, .gmpk, .zip або папку сюди",
    drop_active: "Відпусти, щоб відкрити в gmvm-rs",
    recent_games: "Останні ігри",
    no_recent_games: "Ігор ще немає. Натисни «Відкрити гру / архів» або перетягни папку сюди.",
    launch_btn: "Грати",
    remove_btn: "Прибрати",
    scale_label: "Масштаб вікна",
    scale_auto: "Авто",
    fullscreen_label: "Запуск на весь екран",
    volume_label: "Гучність",
    extra_args_label: "Додаткові аргументи гри",
    launch_options: "Параметри запуску",
    active_session: "Активна сесія",
    current_room: "Кімната",
    close_overlay: "Закрити (F1 / Esc)",
    filter_placeholder: "Пошук у бібліотеці...",

    tool_decompiler: "Декомпілятор",
    tool_saves: "Сейви",
    tool_serve: "Веб-сервер",
    tool_pack_zip: "ZIP-архів",
    tool_gmpk: "GMPK",
    browse_btn: "Огляд",
    run_btn: "Запустити",
    cancel_btn: "Скасувати",
    working_label: "Виконується...",
    output_log: "Журнал",
    clear_log: "Очистити",

    dec_input_label: "Архів гри (data.win / game.unx)",
    dec_output_label: "Папка вихідного проєкту",
    dec_target_label: "Цільова платформа",
    dec_mus_label: "Зовнішня папка mus/ (необов'язково)",
    dec_name_label: "Назва проєкту (необов'язково)",
    dec_start_btn: "Декомпілювати у GMS2-проєкт",

    sav_mode_label: "Напрямок",
    sav_mode_to_pc: "Web JSON -> ПК сейви",
    sav_mode_to_web: "ПК сейви -> Web JSON",
    sav_input_label: "Вхідний файл або папка",
    sav_output_label: "Шлях збереження (необов'язково)",
    sav_game_label: "Назва гри / простір імен",
    sav_policy_label: "Якщо файли існують",
    sav_policy_skip: "Пропустити існуючі",
    sav_policy_overwrite: "Перезаписати",
    sav_convert_btn: "Конвертувати сейви",
    sav_list_btn: "Список ПК сейвів",

    srv_game_label: "Папка гри або data.win",
    srv_host_label: "Адреса прив'язки",
    srv_port_label: "Порт",
    srv_start_btn: "Запустити веб-сервер",
    srv_running: "Веб-сервер працює у фоні",

    zip_input_label: "Папка гри",
    zip_output_label: "Вихідний .zip файл",
    zip_pack_btn: "Запакувати Web ZIP",

    gmpk_mode_pack: "Пакувати",
    gmpk_mode_inspect: "Огляд",
    gmpk_mode_verify: "Перевірка",
    gmpk_mode_extract: "Розпакувати",
    gmpk_input_dir: "Папка гри",
    gmpk_archive_path: "Архів GMPK (.gmpk)",
    gmpk_extract_dir: "Папка для розпакування",
    gmpk_codec_label: "Кодек стиснення",
    gmpk_chunk_label: "Розмір чанка",
    gmpk_start_btn: "Виконати задачу GMPK",

    hotkeys_title: "Гарячі клавіші",
    hotkeys_hint: "Зберігаються у ~/.config/gmvm/hotkeys.json і підхоплюються грою на льоту.",
    hk_toggle_menu: "Відкрити оверлей",
    hk_pause: "Пауза / продовжити",
    hk_toggle_fps: "FPS та швидкість",
    hk_toggle_mute: "Вимк. / увімк. звук",
    hk_fullscreen: "Повний екран",
    hk_screenshot: "Скріншот (PNG)",
    hk_fast_forward: "Прискорення (утримувати)",
    hk_save_btn: "Зберегти клавіші",
    hk_reset_btn: "Скинути стандартні",
    hk_saved_toast: "Клавіші збережено!",

    settings_title: "Налаштування",
    language_label: "Мова інтерфейсу",
    language_desc: "За замовчуванням англійська. Перемикається миттєво без перезапуску.",
    defaults_section: "Параметри запуску за замовчуванням",
    ui_section: "Інтерфейс та анімації",
    theme_label: "Колірна тема",
    theme_crimson: "Багряно-червона",
    theme_ocean: "Океансько-синя",
    theme_emerald: "Смарагдова",
    theme_amethyst: "Аметистова",
    theme_amoled: "AMOLED Чорна",
    overscroll_label: "Android 12+ Stretch Overscroll",
    overscroll_desc: "Пружне розтягування списку при прокрутці за верхній або нижній край.",

    help_title: "Швидка довідка",
    help_body: "Керування та гарячі клавіші:\n\
• Стрілки / WASD — Рух\n\
• Z / Enter — Підтвердити / дія\n\
• X / Shift — Скасувати / біг\n\
• C / Ctrl — Меню\n\
• F1 — Відкрити / закрити цей оверлей\n\
• F2 — Пауза / продовжити гру\n\
• F3 — Показати FPS і швидкість\n\
• F8 — Вимкнути / увімкнути звук\n\
• F11 — Повноекранний режим\n\
• F12 — Зберегти PNG-скріншот\n\
• Tab (утримувати) — Прискорення 4×\n\n\
Розумне відкриття ігор:\n\
Обери будь-який data.win, game.unx, game.ios, game.droid, архів .gmpk, .zip або папку гри — gmvm-rs розпізнає формат автоматично.",

    about_title: "Про gmvm-rs",
    about_desc: "Швидкий Rust-рантайм, GML-декомпілятор та набір інструментів для архівів GameMaker VM із нативним інтерфейсом egui у стилі Material Design 3.",
    about_license: "Ліцензія: GNU General Public License v3.0 (GPL-3.0-or-later)",
    about_compat: "Сумісність: DELTARUNE Розділи 1–5 проходяться повністю • Розділ 6 очікує релізу",
};

pub fn tr(lang: Lang) -> &'static Strings {
    match lang {
        Lang::En => &EN,
        Lang::Uk => &UK,
    }
}
