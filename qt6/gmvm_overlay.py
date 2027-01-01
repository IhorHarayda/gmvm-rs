#!/usr/bin/env python3
"""
gmvm-rs Qt6 Side Overlay & Desktop Launcher.

Features:
  - Startup CLI binary selector (with Skip -> disables/grays out binary-powered actions)
  - Sidebar navigation: Game, Tools, Bindings, Help, About
  - Open Game page: unified launcher for .zip archives, game folders, and smart data.win
  - Tools tab (nested sub-tabs): Decompiler, Save Tools, Web Server, Pack & Inspect
  - Bindings tab: live hotkey rebinding saved to ~/.config/gmvm/hotkeys.json
  - Help tab: clickable command list -> full detail view
  - About tab: minimalist geometric gmvm-rs SVG logo & CLI binary settings
  - Clean exit on ✕ / Esc / Ctrl+C; supports PyQt6 and PySide6 automatically
"""

import argparse
import json
import os
import shutil
import signal
import sys
import zipfile
from pathlib import Path

try:
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import gmvm_pak_tool
except Exception:
    gmvm_pak_tool = None

QT_BINDING = None
try:
    from PyQt6.QtCore import QEvent, Qt, QSize, QProcess, QUrl
    from PyQt6.QtGui import QDesktopServices, QKeyEvent
    from PyQt6.QtWidgets import (
        QApplication,
        QCheckBox,
        QComboBox,
        QDialog,
        QFileDialog,
        QFrame,
        QGridLayout,
        QHBoxLayout,
        QLabel,
        QLineEdit,
        QPlainTextEdit,
        QPushButton,
        QScrollArea,
        QSizePolicy,
        QSlider,
        QSpinBox,
        QStackedWidget,
        QVBoxLayout,
        QWidget,
    )
    try:
        from PyQt6.QtSvgWidgets import QSvgWidget
    except Exception:
        QSvgWidget = None
    QT_BINDING = "PyQt6"
except ImportError:
    try:
        from PySide6.QtCore import QEvent, Qt, QSize, QProcess, QUrl
        from PySide6.QtGui import QDesktopServices, QKeyEvent
        from PySide6.QtWidgets import (
            QApplication,
            QCheckBox,
            QComboBox,
            QDialog,
            QFileDialog,
            QFrame,
            QGridLayout,
            QHBoxLayout,
            QLabel,
            QLineEdit,
            QPlainTextEdit,
            QPushButton,
            QScrollArea,
            QSizePolicy,
            QSlider,
            QSpinBox,
            QStackedWidget,
            QVBoxLayout,
            QWidget,
        )
        try:
            from PySide6.QtSvgWidgets import QSvgWidget
        except Exception:
            QSvgWidget = None
        QT_BINDING = "PySide6"
    except ImportError:
        sys.stderr.write(
            "gmvm Qt6 overlay: PyQt6 або PySide6 не знайдено.\n"
            "Встанови один із пакетів:\n"
            "  Linux/PC: pip install PyQt6   (або PySide6)\n"
            "  Termux:   pkg install x11-repo && pkg install pyqt6\n"
        )
        sys.exit(2)


DEFAULT_HOTKEYS = {
    "toggle_menu": "F1",
    "pause": "F2",
    "toggle_fps": "F3",
    "toggle_mute": "F8",
    "toggle_fullscreen": "F11",
    "screenshot": "F12",
    "fast_forward": "Tab",
}

BINDING_META = [
    ("toggle_menu", "Бокове меню (Qt6)", "Відкрити або сховати цю панель"),
    ("pause", "Пауза / Продовжити", "Поставити емуляцію гри на паузу"),
    ("toggle_fps", "Оверлей FPS", "Лічильник FPS у кутку кадру"),
    ("toggle_mute", "Звук (Вимк/Увімк)", "Миттєво заглушити або повернути аудіо"),
    ("toggle_fullscreen", "Повний екран", "Перемкнути віконний / повноекранний режим"),
    ("screenshot", "Скріншот (PNG)", "Зберегти кадр у папку screenshots/"),
    ("fast_forward", "Прискорення 4×", "Утримуй для швидкої прокрутки діалогів"),
]

COMMANDS_HELP = [
    {
        "cmd": "gmvm <шлях>",
        "short": "Швидкий запуск гри без підкоманди",
        "syntax": "gmvm <data.win|dir> [прапорці play]",
        "desc": (
            "Автоматично розпізнає файл гри або папку (шукає data.win, game.unx, "
            "game.ios або game.droid усередині) і одразу відкриває гру у вікні."
        ),
        "options": [
            ("-f, --fullscreen", "Запустити у повноекранному режимі"),
            ("--scale <N>", "Цілочисельний pixel-perfect масштаб (1..16)"),
            ("--volume <val>", "Гучність аудіо (0.0..1.0 або 0..100%)"),
            ("--save-dir <dir>", "Окрема папка сейвів для тестів"),
        ],
        "examples": ["gmvm ./DELTARUNE", "gmvm ./DELTARUNE/data.win -f --scale 2"],
    },
    {
        "cmd": "gmvm play",
        "short": "Запуск гри у вікні з аудіо, геймпадом і хоткеями",
        "syntax": "gmvm play <data.win|dir> [опції] [-- game-args]",
        "desc": (
            "Відкриває інтерактивне вікно (wgpu або апаратний SDL2 OpenGL на Termux/X11) "
            "зі звуком, геймпадом, емуляторними хоткеями та цією Qt6 панеллю."
        ),
        "options": [
            ("-f, --fullscreen", "Старт у повноекранному режимі"),
            ("--scale <N>", "Фіксований pixel-perfect масштаб вікна"),
            ("--volume <val>", "Майстер-гучність (0.7 або 70%)"),
            ("--mute", "Запустити без звуку"),
            ("--save-dir <dir>", "Перевизначити папку збережень"),
            ("--no-overlay", "Вимкнути відкриття Qt6 меню по F1"),
            ("--frames <N>", "Автоматично вийти після N кадрів"),
        ],
        "examples": ["gmvm play ./DELTARUNE --scale 2 --volume 80%"],
    },
    {
        "cmd": "gmvm serve",
        "short": "Вбудований веб-сервер із автозавантаженням і главами",
        "syntax": "gmvm serve [dir|data.win] [-p PORT] [--host ADDR]",
        "desc": (
            "Піднімає вбудований HTTP-сервер прямо з Rust для WASM-версії (web/). "
            "Автоматично підхоплює гру та глави у браузері без ручного .zip."
        ),
        "options": [
            ("-p, --port <PORT>", "Порт HTTP-сервера (за замовчуванням 8080)"),
            ("--host <ADDR>", "Адреса прив'язки (за замовчуванням 0.0.0.0)"),
            ("--web-dir <dir>", "Шлях до папки web/ (автовизначення)"),
        ],
        "examples": ["gmvm serve ./DELTARUNE --port 8080"],
    },
    {
        "cmd": "gmvm pack",
        "short": "Чисте пакування гри у .zip для веб-плеєра",
        "syntax": "gmvm pack <game_dir> [-o game.zip]",
        "desc": (
            "Пакує data.win/game.unx/game.ios, audiogroup*.dat, mus/, lang/ та глави "
            "у чистий Store .zip, відкидаючи .exe, .dll, .pdb та інше сміття."
        ),
        "options": [("-o, -out, --out <zip>", "Шлях вихідного .zip файлу")],
        "examples": ["gmvm pack ./DELTARUNE -o deltarune.zip"],
    },
    {
        "cmd": "gmvm saves",
        "short": "Конвертор сейвів Web JSON <-> ПК",
        "syntax": "gmvm saves [to-pc|to-web] [input] [опції]",
        "desc": (
            "Двосторонній конвертор між JSON-бекапами веб-плеєра (IndexedDB) та нативними "
            "сейвами ранера по підпапках назв ігор (наприклад DELTARUNE/)."
        ),
        "options": [
            ("to-pc <backup.json>", "Web JSON -> ПК файли"),
            ("to-web [save_dir]", "ПК -> Web JSON (без шляху бере папку ранера)"),
            ("-i, --install", "Встановити ПК сейви одразу в папку ранера"),
            ("-g, --game <Name>", "Назва гри/підпапки"),
            ("-o, -out <path>", "Вихідна папка або .json файл"),
            ("-y, --yes / --skip-existing", "Політика перезапису існуючих файлів"),
            ("--list", "Список ігор у стандартній папці сейвів"),
        ],
        "examples": ["gmvm saves backup.json -i", "gmvm saves to-web"],
    },
    {
        "cmd": "gmvm decompile",
        "short": "Декомпіляція архіву в проєкт GameMaker LTS 2026",
        "syntax": "gmvm decompile <archive> -out <dir> [-t platform]",
        "desc": (
            "Нативний Rust-декомпілятор байткоду GMS2 у читабельний GML та повний "
            "проєкт .yyp/.yy (спрайти, кімнати, об'єкти, шейдери, звуки, шрифти)."
        ),
        "options": [
            ("-o, -out <dir>", "Папка експорту проєкту"),
            ("-t, --target <p>", "Профіль: universal, html5 або linux"),
            ("--mus <dir>", "Зовнішня папка mus/ -> datafiles/mus/"),
            ("--name <Project>", "Перейменувати .yyp проєкт"),
            ("--only-code <id>", "Декомпілювати один скрипт у stdout"),
        ],
        "examples": ["gmvm decompile data.win -out ./exported -t universal"],
    },
    {
        "cmd": "gmvm run",
        "short": "Headless-прогін для тестів, реплеїв і дампів кадрів",
        "syntax": "gmvm run <data.win|dir> [--frames N] [опції]",
        "desc": "Запускає гру без вікна для автотестів, профілювання, реплеїв та PNG-дампів.",
        "options": [
            ("--frames <N>", "Кількість кадрів (дефолт 60)"),
            ("--input <keys.txt>", "Скрипт реплею клавіш"),
            ("-o, --output <png>", "Зберегти фінальний кадр у PNG"),
            ("--dump <DIR:N>", "Дампити PNG кожні N кадрів"),
        ],
        "examples": ["gmvm run data.win --frames 120 -o frame.png"],
    },
    {
        "cmd": "gmvm info / disasm / call",
        "short": "Інспекція чанків, дизасемблер і виклик скриптів",
        "syntax": "gmvm info <archive>  |  disasm <archive> <code>  |  call ...",
        "desc": "Низькорівневий аналіз чанків, байткоду та одиничний запуск скриптів.",
        "options": [
            ("info <archive>", "Версія, розміри, кімнати та таблиця чанків"),
            ("disasm <arc> <id>", "Дизасемблювати скрипт за назвою або #id"),
            ("call <arc> <id> ...", "Викликати скрипт із аргументами"),
        ],
        "examples": ["gmvm info data.win", "gmvm disasm data.win #0"],
    },
]


def config_dir() -> Path:
    if sys.platform == "win32":
        appdata = os.environ.get("APPDATA", "").strip()
        if appdata:
            return Path(appdata) / "gmvm"
    xdg = os.environ.get("XDG_CONFIG_HOME", "").strip()
    if xdg:
        return Path(xdg) / "gmvm"
    return Path.home() / ".config" / "gmvm"


def cache_dir() -> Path:
    xdg = os.environ.get("XDG_CACHE_HOME", "").strip()
    if xdg:
        return Path(xdg) / "gmvm"
    return Path.home() / ".cache" / "gmvm"


def hotkeys_config_path() -> Path:
    custom = os.environ.get("GMVM_HOTKEYS_PATH", "").strip()
    return Path(custom) if custom else config_dir() / "hotkeys.json"


def gui_config_path() -> Path:
    return config_dir() / "gui_config.json"


def load_gui_config() -> dict:
    p = gui_config_path()
    if p.is_file():
        try:
            raw = json.loads(p.read_text(encoding="utf-8"))
            if isinstance(raw, dict):
                return raw
        except Exception:
            pass
    return {"binary": "", "recent_games": []}


def save_gui_config(cfg: dict):
    p = gui_config_path()
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(json.dumps(cfg, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


def load_hotkeys() -> dict:
    path = hotkeys_config_path()
    data = dict(DEFAULT_HOTKEYS)
    if path.is_file():
        try:
            raw = json.loads(path.read_text(encoding="utf-8"))
            if isinstance(raw, dict):
                for k in DEFAULT_HOTKEYS:
                    if isinstance(raw.get(k), str) and raw[k].strip():
                        data[k] = raw[k].strip()
        except Exception:
            pass
    return data


def save_hotkeys(data: dict) -> Path:
    path = hotkeys_config_path()
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    return path


def is_valid_binary(path_str: str) -> bool:
    if not path_str:
        return False
    p = Path(path_str)
    return p.is_file() and os.access(p, os.X_OK)


def autodetect_binary() -> str:
    script_root = Path(__file__).resolve().parent.parent
    candidates = [
        script_root / "target" / "release" / "gmvm",
        script_root / "target" / "release" / "gmvm.exe",
        script_root / "target" / "debug" / "gmvm",
        Path.cwd() / "target" / "release" / "gmvm",
        Path.cwd() / "gmvm",
    ]
    for c in candidates:
        if c.is_file() and os.access(c, os.X_OK):
            return str(c)
    in_path = shutil.which("gmvm")
    return in_path or ""


def extract_zip_for_launch(zip_path: Path) -> Path:
    stat = zip_path.stat()
    tag = f"{zip_path.stem}_{int(stat.st_mtime)}_{stat.st_size}"
    dest = cache_dir() / "unpacked" / tag
    marker = dest / ".gmvm_ready"
    if not marker.is_file():
        if dest.exists():
            shutil.rmtree(dest, ignore_errors=True)
        dest.mkdir(parents=True, exist_ok=True)
        with zipfile.ZipFile(zip_path, "r") as zf:
            for member in zf.infolist():
                # Guard against zip-slip traversal
                rel = Path(member.filename)
                if rel.is_absolute() or ".." in rel.parts:
                    continue
                zf.extract(member, dest)
        marker.write_text(str(zip_path), encoding="utf-8")

    # Find best entry archive inside extracted folder (prefer root data.win / game.unx / game.ios)
    preferred = ("data.win", "game.unx", "game.ios", "game.droid")
    found = []
    for root, _dirs, files in os.walk(dest):
        for fname in files:
            low = fname.lower()
            if low.endswith((".win", ".unx", ".ios", ".droid")):
                p = Path(root) / fname
                depth = len(p.relative_to(dest).parts)
                prio = 0 if low in preferred else 1
                found.append((depth, prio, str(p), p))
    if not found:
        raise RuntimeError(f"У ZIP-архіві '{zip_path.name}' не знайдено data.win / game.unx / game.ios")
    found.sort(key=lambda x: (x[0], x[1], x[2]))
    return found[0][3]


def qt_key_to_name(key: int) -> str | None:
    special = {
        Qt.Key.Key_F1: "F1", Qt.Key.Key_F2: "F2", Qt.Key.Key_F3: "F3",
        Qt.Key.Key_F4: "F4", Qt.Key.Key_F5: "F5", Qt.Key.Key_F6: "F6",
        Qt.Key.Key_F7: "F7", Qt.Key.Key_F8: "F8", Qt.Key.Key_F9: "F9",
        Qt.Key.Key_F10: "F10", Qt.Key.Key_F11: "F11", Qt.Key.Key_F12: "F12",
        Qt.Key.Key_Tab: "Tab", Qt.Key.Key_Backspace: "Backspace",
        Qt.Key.Key_Return: "Enter", Qt.Key.Key_Enter: "Enter",
        Qt.Key.Key_Space: "Space", Qt.Key.Key_Insert: "Insert",
        Qt.Key.Key_Delete: "Delete", Qt.Key.Key_Home: "Home",
        Qt.Key.Key_End: "End", Qt.Key.Key_PageUp: "PageUp",
        Qt.Key.Key_PageDown: "PageDown", Qt.Key.Key_QuoteLeft: "Grave",
        Qt.Key.Key_Minus: "Minus", Qt.Key.Key_Equal: "Equals",
        Qt.Key.Key_BracketLeft: "[", Qt.Key.Key_BracketRight: "]",
        Qt.Key.Key_Backslash: "\\", Qt.Key.Key_Semicolon: ";",
        Qt.Key.Key_Apostrophe: "'", Qt.Key.Key_Comma: ",",
        Qt.Key.Key_Period: ".", Qt.Key.Key_Slash: "/",
    }
    if key in special:
        return special[key]
    if Qt.Key.Key_A <= key <= Qt.Key.Key_Z:
        return chr(ord("A") + (key - Qt.Key.Key_A))
    if Qt.Key.Key_0 <= key <= Qt.Key.Key_9:
        return chr(ord("0") + (key - Qt.Key.Key_0))
    return None


ASSETS = Path(__file__).resolve().parent / "assets"

# Палітра: графіт + один жовтий акцент.
QSS = """
QDialog { background: transparent; }
#RootPanel { background: rgba(17, 17, 20, 248); border: 1px solid #34343c; border-radius: 12px; }
QWidget { color: #e8e8ec; font-size: 12px; }
QLabel { background: transparent; }
QToolTip { background: #232329; color: #e8e8ec; border: 1px solid #44444e; padding: 4px 6px; }

#Brand { font-size: 17px; font-weight: 800; color: #ffffff; }
#BrandAccent { font-size: 17px; font-weight: 800; color: #f5c542; }
#HeaderSub, #MutedText { font-size: 11px; color: #8d8d99; }
#PageTitle { font-size: 16px; font-weight: 700; color: #ffffff; }
#SectionTitle { font-size: 11px; font-weight: 700; color: #8d8d99; margin-top: 6px; }
#FieldLabel { color: #b4b4be; }
#Strong { font-weight: 600; color: #f4f4f6; }
#ErrorText { font-size: 11px; color: #ff8a80; }
#StatusLbl { font-size: 11px; color: #f5c542; }
#Divider { background: #2a2a31; max-height: 1px; min-height: 1px; border: none; }

#Rail { border: none; border-right: 1px solid #2a2a31; }
#NavBtn {
    background: transparent; color: #9a9aa6; border: none; border-left: 2px solid transparent;
    padding: 9px 10px; text-align: left; font-weight: 600;
}
#NavBtn:hover { color: #ffffff; background: #1c1c21; }
#NavBtn:checked { color: #f5c542; border-left-color: #f5c542; background: #1f1d17; }
#Segments { background: #1a1a1f; border: 1px solid #2a2a31; border-radius: 8px; }
#SegBtn {
    background: transparent; color: #9a9aa6; border: none; border-radius: 5px;
    padding: 5px 4px; font-size: 11px; font-weight: 600;
}
#SegBtn:hover { color: #ffffff; }
#SegBtn:checked { background: #34343c; color: #ffffff; }

QPushButton {
    background: #232329; color: #e8e8ec; border: 1px solid #35353e;
    border-radius: 6px; padding: 6px 10px; font-weight: 600;
}
QPushButton:hover { background: #2d2d35; border-color: #50505c; }
QPushButton:pressed { background: #1d1d22; }
QPushButton:focus { border-color: #f5c542; }
#PrimaryBtn {
    background: #f5c542; color: #17140a; border: 1px solid #f5c542;
    padding: 9px 14px; font-weight: 800;
}
#PrimaryBtn:hover { background: #ffd65c; border-color: #ffd65c; }
#PrimaryBtn:pressed { background: #dcae2f; }
#PrimaryBtn:focus { border-color: #ffffff; }
#DangerBtn { background: #d9534f; color: #ffffff; border: 1px solid #d9534f; padding: 9px 14px; font-weight: 800; }
#DangerBtn:hover { background: #e8635f; }
QPushButton:disabled, #PrimaryBtn:disabled, #DangerBtn:disabled {
    background: #1c1c21; color: #5b5b66; border-color: #2a2a31;
}
#CloseBtn, #LinkBtn { background: transparent; border: 1px solid transparent; color: #9a9aa6; }
#CloseBtn { min-width: 26px; max-width: 26px; min-height: 26px; max-height: 26px; padding: 0; font-size: 13px; }
#CloseBtn:hover { background: #d9534f; color: #ffffff; }
#LinkBtn { padding: 3px 6px; font-size: 11px; }
#LinkBtn:hover { color: #f5c542; background: transparent; }

#KeyBtn {
    background: #232329; color: #ffffff; border: 1px solid #44444e; border-bottom: 3px solid #44444e;
    font-family: monospace; font-weight: 700; min-width: 66px; max-width: 90px;
}
#KeyBtn:hover { border-color: #f5c542; }
#KeyBtn[capturing="true"] { background: #f5c542; border-color: #c99a22; color: #17140a; }

QLineEdit, QComboBox, QSpinBox {
    background: #0c0c0e; border: 1px solid #2f2f37; border-radius: 6px;
    padding: 5px 8px; min-height: 18px;
    selection-background-color: #f5c542; selection-color: #17140a;
}
QLineEdit:focus, QComboBox:focus, QSpinBox:focus { border-color: #f5c542; }
QLineEdit:disabled, QComboBox:disabled { color: #5b5b66; }
QComboBox::drop-down { border: none; width: 22px; }
QComboBox::down-arrow { image: url("@A@/chevron_down.svg"); width: 10px; height: 10px; }
QComboBox QAbstractItemView {
    background: #1a1a1f; border: 1px solid #44444e; outline: 0;
    selection-background-color: #f5c542; selection-color: #17140a;
}
QSpinBox::up-button, QSpinBox::down-button { background: transparent; border: none; width: 16px; }
QSpinBox::up-arrow { image: url("@A@/chevron_up.svg"); width: 8px; height: 8px; }
QSpinBox::down-arrow { image: url("@A@/chevron_down.svg"); width: 8px; height: 8px; }
QCheckBox { spacing: 7px; }
QCheckBox::indicator { width: 14px; height: 14px; border: 1px solid #55555f; border-radius: 3px; background: #0c0c0e; }
QCheckBox::indicator:hover, QCheckBox::indicator:focus { border-color: #f5c542; }
QCheckBox::indicator:checked { background: #f5c542; border-color: #f5c542; image: url("@A@/check.svg"); }
QCheckBox::indicator:disabled { background: #232329; border-color: #35353e; }
QSlider::groove:horizontal { height: 4px; background: #2f2f37; border-radius: 2px; }
QSlider::sub-page:horizontal { background: #f5c542; border-radius: 2px; }
QSlider::handle:horizontal { background: #ffffff; width: 12px; margin: -5px 0; border-radius: 6px; }

QPlainTextEdit {
    background: #0a0a0c; color: #c6c6ce; border: 1px solid #26262d; border-radius: 6px;
    font-family: monospace; font-size: 11px; padding: 6px;
    selection-background-color: #f5c542; selection-color: #17140a;
}
QScrollArea, #ScrollBody { background: transparent; border: none; }
QScrollBar:vertical { background: transparent; width: 6px; margin: 0; }
QScrollBar::handle:vertical { background: #3c3c46; min-height: 30px; border-radius: 3px; }
QScrollBar::handle:vertical:hover { background: #f5c542; }
QScrollBar::add-line:vertical, QScrollBar::sub-line:vertical { height: 0; border: none; }
QScrollBar::add-page:vertical, QScrollBar::sub-page:vertical { background: none; }

#Row { background: transparent; border: none; border-bottom: 1px solid #26262d; }
#Row:hover { background: #1c1c21; }
#RowTitle { font-weight: 600; color: #ffffff; }
#CmdTitle { font-family: monospace; font-weight: 700; color: #ffffff; }
#Chevron { font-size: 16px; color: #6c6c78; }
#CmdCode {
    font-family: monospace; font-size: 11px; color: #f5d77a;
    background: #0a0a0c; border: 1px solid #26262d; border-radius: 6px; padding: 7px 9px;
}
#OptFlag { font-family: monospace; font-size: 11px; font-weight: 700; color: #f4f4f6; margin-top: 4px; }

#BinaryBanner, #BinaryBannerOk { background: transparent; border: none; border-top: 1px solid #2a2a31; }
#BinDot { font-size: 10px; color: #f5c542; }
#BinaryBannerOk #BinDot { color: #63c77e; }
""".replace("@A@", ASSETS.as_posix())


class ClickableRow(QFrame):
    """Рядок списку, що клікається мишею або клавішами Enter / Пробіл."""

    def __init__(self, title: str, subtitle: str, on_click, title_name: str = "CmdTitle", badge: str = "›"):
        super().__init__()
        self._on_click = on_click
        self.setObjectName("Row")
        self.setCursor(Qt.CursorShape.PointingHandCursor)
        self.setFocusPolicy(Qt.FocusPolicy.TabFocus)
        self.setSizePolicy(QSizePolicy.Policy.Expanding, QSizePolicy.Policy.Minimum)

        row = QHBoxLayout(self)
        row.setContentsMargins(4, 8, 6, 9)
        row.setSpacing(8)

        text_col = QVBoxLayout()
        text_col.setSpacing(2)
        lbl_t = QLabel(title)
        lbl_t.setObjectName(title_name)
        lbl_s = QLabel(subtitle)
        lbl_s.setObjectName("MutedText")
        lbl_s.setWordWrap(True)
        chev = QLabel(badge)
        chev.setObjectName("Chevron")
        for lbl in (lbl_t, lbl_s, chev):
            lbl.setAttribute(Qt.WidgetAttribute.WA_TransparentForMouseEvents, True)

        text_col.addWidget(lbl_t)
        text_col.addWidget(lbl_s)
        row.addLayout(text_col, 1)
        row.addWidget(chev)

    def mouseReleaseEvent(self, event):
        if event.button() == Qt.MouseButton.LeftButton and self.rect().contains(event.position().toPoint()):
            self._on_click()
            event.accept()
            return
        super().mouseReleaseEvent(event)

    def keyPressEvent(self, event):
        if event.key() in (Qt.Key.Key_Return, Qt.Key.Key_Enter, Qt.Key.Key_Space):
            self._on_click()
            event.accept()
            return
        super().keyPressEvent(event)


class Switcher(QWidget):
    """Навігація: вертикальна рейка або горизонтальні сегменти + стек сторінок."""

    def __init__(self, vertical: bool):
        super().__init__()
        self.stack = QStackedWidget()
        self.buttons: list[QPushButton] = []
        self._btn_name = "NavBtn" if vertical else "SegBtn"

        bar = QFrame()
        bar.setObjectName("Rail" if vertical else "Segments")
        if vertical:
            bar.setFixedWidth(104)
            outer = QHBoxLayout(self)
            self._bar_layout = QVBoxLayout(bar)
            self._bar_layout.setContentsMargins(0, 6, 0, 0)
            self._bar_layout.setSpacing(2)
            self._bar_layout.addStretch(1)
        else:
            outer = QVBoxLayout(self)
            self._bar_layout = QHBoxLayout(bar)
            self._bar_layout.setContentsMargins(3, 3, 3, 3)
            self._bar_layout.setSpacing(2)
        self._vertical = vertical
        outer.setContentsMargins(0, 0, 0, 0)
        outer.setSpacing(12 if vertical else 8)
        outer.addWidget(bar)
        outer.addWidget(self.stack, 1)

    def addTab(self, page: QWidget, label: str):
        idx = len(self.buttons)
        btn = QPushButton(label)
        btn.setObjectName(self._btn_name)
        btn.setCheckable(True)
        btn.setCursor(Qt.CursorShape.PointingHandCursor)
        btn.clicked.connect(lambda _checked=False, i=idx: self.setCurrentIndex(i))
        self.buttons.append(btn)
        if self._vertical:
            self._bar_layout.insertWidget(idx, btn)
        else:
            self._bar_layout.addWidget(btn, 1)
        self.stack.addWidget(page)
        if idx == 0:
            self.setCurrentIndex(0)

    def setCurrentIndex(self, idx: int):
        self.stack.setCurrentIndex(idx)
        for i, b in enumerate(self.buttons):
            b.setChecked(i == idx)

    def count(self) -> int:
        return self.stack.count()


def make_label(text: str, name: str, wrap: bool = False) -> QLabel:
    lbl = QLabel(text)
    lbl.setObjectName(name)
    lbl.setWordWrap(wrap)
    return lbl


def make_button(text: str, on_click=None, name: str = "", tip: str = "") -> QPushButton:
    btn = QPushButton(text)
    if name:
        btn.setObjectName(name)
    if tip:
        btn.setToolTip(tip)
    btn.setCursor(Qt.CursorShape.PointingHandCursor)
    if on_click is not None:
        btn.clicked.connect(lambda _checked=False: on_click())
    return btn


def make_row(*items) -> QHBoxLayout:
    """Ряд віджетів; перший елемент (поле) розтягується."""
    row = QHBoxLayout()
    row.setSpacing(6)
    for i, w in enumerate(items):
        row.addWidget(w, 1 if i == 0 else 0)
    return row


def make_form(rows) -> QGridLayout:
    """Форма 'підпис | поле'. rows: [(підпис, віджет або layout)]."""
    grid = QGridLayout()
    grid.setHorizontalSpacing(10)
    grid.setVerticalSpacing(7)
    grid.setColumnStretch(1, 1)
    for r, (label, field) in enumerate(rows):
        grid.addWidget(make_label(label, "FieldLabel"), r, 0)
        if isinstance(field, QWidget):
            grid.addWidget(field, r, 1)
        else:
            grid.addLayout(field, r, 1)
    return grid


def make_log(placeholder: str) -> QPlainTextEdit:
    log = QPlainTextEdit()
    log.setReadOnly(True)
    log.setMinimumHeight(110)
    log.setPlaceholderText(placeholder)
    return log


def make_divider() -> QFrame:
    line = QFrame()
    line.setObjectName("Divider")
    return line


class BinarySetupDialog(QDialog):
    """Startup prompt asking user to pick the compiled `gmvm` CLI binary (or Skip)."""

    def __init__(self, suggested: str = "", parent=None):
        super().__init__(parent)
        self.selected_binary: str = ""
        self.setWindowTitle("gmvm-rs · Вибір бінарника")
        self.setWindowFlags(Qt.WindowType.FramelessWindowHint | Qt.WindowType.Dialog)
        self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground, True)
        self.setFixedWidth(440)

        outer = QVBoxLayout(self)
        outer.setContentsMargins(8, 8, 8, 8)
        card = QFrame()
        card.setObjectName("RootPanel")
        outer.addWidget(card)

        v = QVBoxLayout(card)
        v.setContentsMargins(20, 18, 20, 18)
        v.setSpacing(10)
        v.addWidget(make_label("Обери бінарник gmvm", "PageTitle"))
        desc = make_label(
            "Вкажи шлях до CLI-бінарника (наприклад target/release/gmvm), щоб запускати "
            "ігри, декомпілятор, конвертор сейвів та веб-сервер прямо з GUI.\n\n"
            "Можна пропустити — тоді кнопки, що викликають бінарник, будуть сірими, поки не обереш його пізніше.",
            "MutedText", wrap=True,
        )
        v.addWidget(desc)

        self.path_edit = QLineEdit(suggested)
        self.path_edit.setPlaceholderText("/шлях/до/target/release/gmvm")
        v.addLayout(make_row(self.path_edit, make_button("Огляд…", self._browse)))

        self.err_lbl = make_label("", "ErrorText")
        v.addWidget(self.err_lbl)

        btns = QHBoxLayout()
        btns.addWidget(make_button("Пропустити", self.reject))
        btns.addStretch(1)
        ok = make_button("Підтвердити", self._confirm, "PrimaryBtn")
        ok.setDefault(True)
        btns.addWidget(ok)
        v.addLayout(btns)
        self.setStyleSheet(QSS)
        # Qt не враховує висоту тексту з переносами у безрамковому діалозі.
        desc.setFixedWidth(380)
        desc.ensurePolished()
        desc.setMinimumHeight(desc.heightForWidth(380))

    def _browse(self):
        start_dir = str(Path(self.path_edit.text()).parent) if self.path_edit.text() else str(Path.cwd())
        path, _ = QFileDialog.getOpenFileName(self, "Обрати бінарник gmvm", start_dir)
        if path:
            self.path_edit.setText(path)
            self.err_lbl.setText("")

    def _confirm(self):
        cand = self.path_edit.text().strip()
        if not is_valid_binary(cand):
            self.err_lbl.setText("Файл не знайдено або він не виконуваний (chmod +x).")
            return
        self.selected_binary = cand
        self.accept()


class GmvmOverlay(QWidget):
    def __init__(self, game_title: str = "", cli_binary: str = "", room_name: str = ""):
        super().__init__()
        self.game_title = game_title
        self.room_name = room_name
        self.gui_cfg = load_gui_config()
        self.hotkeys = load_hotkeys()
        self.capturing_action: str | None = None
        self.key_buttons: dict[str, QPushButton] = {}
        self.binary_dependent_widgets: list[QWidget] = []
        self._drag_pos = None

        self.active_procs: list[QProcess] = []
        self.serve_proc: QProcess | None = None

        # Resolve CLI binary: --binary arg > saved config
        self.binary_path = ""
        if cli_binary and is_valid_binary(cli_binary):
            self.binary_path = cli_binary
            self.gui_cfg["binary"] = cli_binary
            save_gui_config(self.gui_cfg)
        elif is_valid_binary(self.gui_cfg.get("binary", "")):
            self.binary_path = self.gui_cfg["binary"]

        flags = Qt.WindowType.FramelessWindowHint | Qt.WindowType.WindowStaysOnTopHint
        self.setWindowFlags(flags)
        self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground, True)
        self.setWindowTitle("gmvm-rs Launcher & Overlay")
        self.resize(560, 700)
        self._dock_right()

        outer = QVBoxLayout(self)
        outer.setContentsMargins(6, 6, 6, 6)
        panel = QFrame()
        panel.setObjectName("RootPanel")
        outer.addWidget(panel)

        root = QVBoxLayout(panel)
        root.setContentsMargins(1, 1, 1, 1)
        root.setSpacing(0)

        header = QHBoxLayout()
        header.setContentsMargins(14, 10, 10, 10)
        header.setSpacing(0)
        header.addWidget(make_label("gmvm", "Brand"))
        header.addWidget(make_label("-rs", "BrandAccent"))
        header.addSpacing(10)
        sub = make_label(game_title if game_title else "Панель керування", "HeaderSub")
        sub.setMinimumWidth(1)
        header.addWidget(sub, 1)
        header.addWidget(make_button("✕", self._quit_app, "CloseBtn", tip="Закрити (Esc)"))
        root.addLayout(header)
        if room_name:
            room_row = QHBoxLayout()
            room_row.setContentsMargins(14, 0, 10, 8)
            room_row.setSpacing(6)
            room_row.addWidget(make_label("Кімната:", "MutedText"))
            room_lbl = make_label(room_name, "HeaderSub")
            room_lbl.setTextInteractionFlags(Qt.TextInteractionFlag.TextSelectableByMouse)
            room_lbl.setMinimumWidth(1)
            room_row.addWidget(room_lbl, 1)
            root.addLayout(room_row)
        root.addWidget(make_divider())

        self.tabs = Switcher(vertical=True)
        self.tabs.addTab(self._build_open_game_tab(), "Гра")
        self.tabs.addTab(self._build_tools_tab(), "Інструменти")
        self.tabs.addTab(self._build_bindings_tab(), "Клавіші")
        self.tabs.addTab(self._build_help_tab(), "Довідка")
        self.tabs.addTab(self._build_about_tab(), "Про gmvm")
        body = QHBoxLayout()
        body.setContentsMargins(0, 0, 4, 0)
        body.addWidget(self.tabs)
        wrap = QVBoxLayout()
        wrap.setContentsMargins(0, 0, 0, 0)
        wrap.addLayout(body)
        root.addLayout(wrap, 1)
        self.tabs.stack.setContentsMargins(0, 10, 0, 8)

        self.bin_bar = QFrame()
        bin_row = QHBoxLayout(self.bin_bar)
        bin_row.setContentsMargins(14, 6, 10, 6)
        bin_row.setSpacing(7)
        self.bin_dot = make_label("●", "BinDot")
        self.bin_lbl = make_label("", "MutedText")
        self.bin_lbl.setMinimumWidth(1)
        bin_row.addWidget(self.bin_dot)
        bin_row.addWidget(self.bin_lbl, 1)
        bin_row.addWidget(make_button("Змінити…", self._pick_binary_dialog, "LinkBtn"))
        root.addWidget(self.bin_bar)

        self.setStyleSheet(QSS)
        self._refresh_binary_state()

    def prompt_binary_if_missing(self):
        if self.binary_path:
            return
        dlg = BinarySetupDialog(suggested=autodetect_binary(), parent=self)
        if dlg.exec() == QDialog.DialogCode.Accepted and dlg.selected_binary:
            self._set_binary(dlg.selected_binary)

    def _set_binary(self, path: str):
        self.binary_path = path
        self.gui_cfg["binary"] = path
        save_gui_config(self.gui_cfg)
        self._refresh_binary_state()

    def _pick_binary_dialog(self):
        start = str(Path(self.binary_path).parent) if self.binary_path else str(Path.cwd())
        path, _ = QFileDialog.getOpenFileName(self, "Обрати бінарник gmvm", start)
        if path and is_valid_binary(path):
            self._set_binary(path)

    def _register_binary_widget(self, widget: QWidget):
        self.binary_dependent_widgets.append(widget)

    def _refresh_binary_state(self):
        has_bin = is_valid_binary(self.binary_path)
        if has_bin:
            short = self.binary_path
            if len(short) > 54:
                short = "…" + short[-53:]
            self.bin_bar.setObjectName("BinaryBannerOk")
            self.bin_lbl.setText(f"CLI: {short}")
            self.bin_lbl.setToolTip(self.binary_path)
        else:
            self.bin_bar.setObjectName("BinaryBanner")
            self.bin_lbl.setText("CLI не обрано — кнопки запуску вимкнені")
            self.bin_lbl.setToolTip("Натисни 'Змінити…', щоб вказати бінарник gmvm")
        for w in (self.bin_bar, self.bin_dot):
            w.style().unpolish(w)
            w.style().polish(w)

        for w in self.binary_dependent_widgets:
            w.setEnabled(has_bin)
            w.setToolTip("" if has_bin else "Спочатку обери CLI-бінарник gmvm (внизу вікна)")

    def _quit_app(self):
        self._stop_all_processes()
        self.close()
        app = QApplication.instance()
        if app is not None:
            app.quit()

    def closeEvent(self, event):
        self._stop_all_processes()
        super().closeEvent(event)
        app = QApplication.instance()
        if app is not None:
            app.quit()

    def _stop_all_processes(self):
        if self.serve_proc is not None and self.serve_proc.state() != QProcess.ProcessState.NotRunning:
            self.serve_proc.terminate()
            if not self.serve_proc.waitForFinished(1200):
                self.serve_proc.kill()
        for p in self.active_procs:
            if p.state() != QProcess.ProcessState.NotRunning:
                p.terminate()

    def _dock_right(self):
        screen = QApplication.primaryScreen()
        if not screen:
            return
        geo = screen.availableGeometry()
        w = min(560, geo.width() - 24)
        h = min(700, geo.height() - 40)
        self.resize(w, h)
        self.move(geo.right() - w - 12, geo.top() + (geo.height() - h) // 2)

    def _make_scroll_container(self) -> tuple[QScrollArea, QVBoxLayout]:
        scroll = QScrollArea()
        scroll.setWidgetResizable(True)
        scroll.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        scroll.setVerticalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAsNeeded)
        scroll.setFrameShape(QFrame.Shape.NoFrame)
        inner = QWidget()
        inner.setObjectName("ScrollBody")
        scroll.viewport().setAutoFillBackground(False)
        layout = QVBoxLayout(inner)
        layout.setContentsMargins(0, 2, 10, 4)
        layout.setSpacing(9)
        scroll.setWidget(inner)
        inner.setAutoFillBackground(False)
        return scroll, layout

    def _run_cli_async(self, args: list[str], log_widget: QPlainTextEdit, done_cb=None):
        if not is_valid_binary(self.binary_path):
            log_widget.appendPlainText("[gmvm] Бінарник не обрано.")
            return None
        log_widget.clear()
        log_widget.appendPlainText(f"$ {Path(self.binary_path).name} {' '.join(args)}\n")
        proc = QProcess(self)
        proc.setProcessChannelMode(QProcess.ProcessChannelMode.MergedChannels)

        def on_output():
            chunk = bytes(proc.readAllStandardOutput()).decode("utf-8", errors="replace")
            if chunk:
                log_widget.insertPlainText(chunk)
                log_widget.verticalScrollBar().setValue(log_widget.verticalScrollBar().maximum())

        def on_finish(code, _status):
            on_output()
            log_widget.appendPlainText(f"\n[Завершено з кодом {code}]")
            if done_cb:
                done_cb(code)

        proc.readyReadStandardOutput.connect(on_output)
        proc.finished.connect(on_finish)
        proc.errorOccurred.connect(
            lambda _e: log_widget.appendPlainText(f"[Помилка процесу: {proc.errorString()}]")
        )
        proc.start(self.binary_path, args)
        self.active_procs.append(proc)
        return proc

    # ── Tab 1: Open Game (.zip | Folder | Smart data.win) ─────────────────────
    def _build_open_game_tab(self) -> QWidget:
        scroll, layout = self._make_scroll_container()
        layout.addWidget(make_label("Запуск гри", "PageTitle"))

        self.open_path_edit = QLineEdit()
        self.open_path_edit.setPlaceholderText("Шлях до .zip, папки гри або data.win…")
        layout.addWidget(self.open_path_edit)

        picks = QHBoxLayout()
        picks.setSpacing(6)
        picks.addWidget(make_button(
            "Архів .zip…", self._pick_game_zip,
            tip="Розпакує в кеш і знайде data.win / game.unx усередині",
        ), 1)
        picks.addWidget(make_button(
            "Папка…", self._pick_game_folder,
            tip="Обери папку (DELTARUNE/, chapter5_windows/) — рушій сам знайде архів",
        ), 1)
        picks.addWidget(make_button(
            "data.win…", self._pick_game_file,
            tip="data.win / game.unx / game.ios — mus/, lang/ та audiogroup поруч підхопляться самі",
        ), 1)
        layout.addLayout(picks)

        self.open_fs_chk = QCheckBox("Повний екран")
        self.open_scale_cb = QComboBox()
        self.open_scale_cb.addItems(["Авто", "1×", "2×", "3×", "4×"])

        self.open_vol_lbl = make_label("100%", "MutedText")
        self.open_vol_lbl.setMinimumWidth(36)
        self.open_vol_lbl.setAlignment(Qt.AlignmentFlag.AlignRight | Qt.AlignmentFlag.AlignVCenter)
        self.open_vol_slider = QSlider(Qt.Orientation.Horizontal)
        self.open_vol_slider.setRange(0, 100)
        self.open_vol_slider.setValue(100)
        self.open_vol_slider.valueChanged.connect(lambda v: self.open_vol_lbl.setText(f"{v}%"))

        self.open_savedir_edit = QLineEdit()
        self.open_savedir_edit.setPlaceholderText("Опційно: окрема --save-dir")
        btn_sd = make_button("…", lambda: self._browse_dir_into(self.open_savedir_edit, "Обрати папку сейвів"))

        layout.addWidget(make_divider())
        layout.addLayout(make_form([
            ("Масштаб", make_row(self.open_scale_cb, self.open_fs_chk)),
            ("Гучність", make_row(self.open_vol_slider, self.open_vol_lbl)),
            ("Сейви", make_row(self.open_savedir_edit, btn_sd)),
        ]))

        self.btn_launch_game = make_button("▶  Запустити гру", self._launch_selected_game, "PrimaryBtn")
        self._register_binary_widget(self.btn_launch_game)
        layout.addWidget(self.btn_launch_game)

        self.open_status = make_label("", "StatusLbl", wrap=True)
        layout.addWidget(self.open_status)

        self.recent_box = QVBoxLayout()
        self.recent_box.setSpacing(0)
        layout.addLayout(self.recent_box)
        self._rebuild_recent_games()

        layout.addStretch(1)
        return scroll

    def _pick_game_zip(self):
        p, _ = QFileDialog.getOpenFileName(self, "Обрати .zip архів гри", str(Path.home()), "ZIP архіви (*.zip);;Усі файли (*)")
        if p:
            self.open_path_edit.setText(p)
            self.open_status.setText("Готово до розпаковки та запуску (.zip)")

    def _pick_game_folder(self):
        p = QFileDialog.getExistingDirectory(self, "Обрати папку з грою", str(Path.home()))
        if p:
            self.open_path_edit.setText(p)
            self.open_status.setText("Обрано папку гри")

    def _pick_game_file(self):
        p, _ = QFileDialog.getOpenFileName(
            self,
            "Обрати data.win / game.unx / game.ios",
            str(Path.home()),
            "GameMaker архіви (*.win *.unx *.ios *.droid);;Усі файли (*)",
        )
        if p:
            self.open_path_edit.setText(p)
            self.open_status.setText("Обрано архів — сусідні папки підхопляться автоматично")

    def _add_recent_game(self, path_str: str):
        rec = [x for x in self.gui_cfg.get("recent_games", []) if x != path_str]
        rec.insert(0, path_str)
        self.gui_cfg["recent_games"] = rec[:5]
        save_gui_config(self.gui_cfg)
        self._rebuild_recent_games()

    def _rebuild_recent_games(self):
        while self.recent_box.count():
            item = self.recent_box.takeAt(0)
            w = item.widget()
            if w is not None:
                w.deleteLater()
        rec = self.gui_cfg.get("recent_games", [])
        if not rec:
            return
        self.recent_box.addWidget(make_label("Нещодавні", "SectionTitle"))
        for path_str in rec:
            p = Path(path_str)
            self.recent_box.addWidget(ClickableRow(
                p.name or path_str,
                path_str,
                lambda s=path_str: self.open_path_edit.setText(s),
                title_name="RowTitle",
                badge="↵",
            ))

    def _launch_selected_game(self):
        raw = self.open_path_edit.text().strip()
        if not raw:
            self.open_status.setText("Спочатку обери .zip, папку або data.win")
            return
        target = Path(raw)
        if not target.exists():
            self.open_status.setText(f"Шлях не знайдено: {raw}")
            return
        try:
            if target.is_file() and target.suffix.lower() == ".zip":
                self.open_status.setText("Розпаковую .zip у кеш…")
                QApplication.processEvents()
                launch_target = extract_zip_for_launch(target)
            else:
                launch_target = target
        except Exception as err:
            self.open_status.setText(f"Помилка: {err}")
            return

        args = ["play", str(launch_target)]
        if self.open_fs_chk.isChecked():
            args.append("--fullscreen")
        scale_idx = self.open_scale_cb.currentIndex()
        if scale_idx > 0:
            args.extend(["--scale", str(scale_idx)])
        vol = self.open_vol_slider.value()
        if vol == 0:
            args.append("--mute")
        elif vol < 100:
            args.extend(["--volume", f"{vol}%"])
        sdir = self.open_savedir_edit.text().strip()
        if sdir:
            args.extend(["--save-dir", sdir])

        self._add_recent_game(raw)
        ok = QProcess.startDetached(self.binary_path, args)
        if ok:
            self.open_status.setText(f"Запущено: {launch_target.name}")
        else:
            self.open_status.setText("Не вдалося запустити процес gmvm")

    # ── Tab 2: Tools (Nested Sub-Tabs: Decompiler, Saves, Web Server, Pack) ───
    def _build_tools_tab(self) -> QWidget:
        self.tool_tabs = Switcher(vertical=False)
        self.tool_tabs.addTab(self._build_decompiler_subtab(), "Декомпілятор")
        self.tool_tabs.addTab(self._build_saves_subtab(), "Сейви")
        self.tool_tabs.addTab(self._build_serve_subtab(), "Веб-сервер")
        self.tool_tabs.addTab(self._build_pack_subtab(), "Пакування")
        if gmvm_pak_tool is not None:
            self.tool_tabs.addTab(
                gmvm_pak_tool.build_gmpk_subtab(
                    self, make_label, make_button, make_row, make_form, make_log
                ),
                "Архів .gmpk",
            )
        return self.tool_tabs

    def _browse_file_into(self, edit: QLineEdit, title: str, flt: str = "Усі файли (*)"):
        p, _ = QFileDialog.getOpenFileName(self, title, str(Path.home()), flt)
        if p:
            edit.setText(p)

    def _browse_save_into(self, edit: QLineEdit, title: str, flt: str = "Усі файли (*)"):
        p, _ = QFileDialog.getSaveFileName(self, title, str(Path.home()), flt)
        if p:
            edit.setText(p)

    def _browse_dir_into(self, edit: QLineEdit, title: str):
        p = QFileDialog.getExistingDirectory(self, title, str(Path.home()))
        if p:
            edit.setText(p)

    # Sub-tab 2.1: Decompiler
    def _build_decompiler_subtab(self) -> QWidget:
        scroll, layout = self._make_scroll_container()

        self.dec_in = QLineEdit()
        self.dec_in.setPlaceholderText("data.win / game.unx / game.ios")
        b1 = make_button("…", lambda: self._browse_file_into(self.dec_in, "Обрати архів", "GameMaker (*.win *.unx *.ios *.droid);;Усі (*)"))
        self.dec_out = QLineEdit("./decompiled_project")
        b2 = make_button("…", lambda: self._browse_dir_into(self.dec_out, "Папка експорту"))
        self.dec_target = QComboBox()
        self.dec_target.addItems(["universal", "html5", "linux"])
        self.dec_mus = QLineEdit()
        self.dec_mus.setPlaceholderText("Опційно: --mus")
        b4 = make_button("…", lambda: self._browse_dir_into(self.dec_mus, "Папка mus/"))
        self.dec_name = QLineEdit()
        self.dec_name.setPlaceholderText("Опційно: --name (назва .yyp)")
        self.dec_only = QLineEdit()
        self.dec_only.setPlaceholderText("Опційно: --only-code (скрипт або #id)")

        layout.addLayout(make_form([
            ("Архів", make_row(self.dec_in, b1)),
            ("Експорт", make_row(self.dec_out, b2)),
            ("Платформа", self.dec_target),
            ("Музика", make_row(self.dec_mus, b4)),
            ("Проєкт", self.dec_name),
            ("Лише код", self.dec_only),
        ]))

        btn_dec = make_button("Декомпілювати", self._run_decompile, "PrimaryBtn")
        self._register_binary_widget(btn_dec)
        layout.addWidget(btn_dec)

        self.dec_log = make_log("Тут з'явиться прогрес декомпіляції або GML-код…")
        layout.addWidget(self.dec_log, 1)
        return scroll

    def _run_decompile(self):
        arc = self.dec_in.text().strip()
        if not arc:
            self.dec_log.setPlainText("Обери data.win / game.unx / game.ios.")
            return
        args = ["decompile", arc, "-out", self.dec_out.text().strip() or "./decompiled_project", "-t", self.dec_target.currentText()]
        if self.dec_mus.text().strip():
            args.extend(["--mus", self.dec_mus.text().strip()])
        if self.dec_name.text().strip():
            args.extend(["--name", self.dec_name.text().strip()])
        if self.dec_only.text().strip():
            args.extend(["--only-code", self.dec_only.text().strip()])
        self._run_cli_async(args, self.dec_log)

    # Sub-tab 2.2: Save Tools
    def _build_saves_subtab(self) -> QWidget:
        scroll, layout = self._make_scroll_container()

        self.sav_mode = QComboBox()
        self.sav_mode.addItems(["Web JSON → ПК (to-pc)", "ПК → Web JSON (to-web)"])
        self.sav_mode.currentIndexChanged.connect(self._update_saves_placeholders)

        self.sav_in = QLineEdit()
        btn_in_file = make_button("Файл", lambda: self._browse_file_into(self.sav_in, "Обрати JSON бекап", "JSON (*.json);;Усі (*)"))
        btn_in_dir = make_button("Папка", lambda: self._browse_dir_into(self.sav_in, "Обрати папку сейвів"))
        self.sav_out = QLineEdit()
        btn_out = make_button("…", self._browse_saves_out)

        self.sav_game = QLineEdit()
        self.sav_game.setPlaceholderText("--game, напр. DELTARUNE")
        btn_list = make_button("Список", lambda: self._run_cli_async(["saves", "--list"], self.sav_log))
        self._register_binary_widget(btn_list)

        self.sav_policy = QComboBox()
        self.sav_policy.addItems(["Пропустити (--skip-existing)", "Перезаписати (-y)"])

        layout.addLayout(make_form([
            ("Напрямок", self.sav_mode),
            ("Джерело", make_row(self.sav_in, btn_in_file, btn_in_dir)),
            ("Вихід", make_row(self.sav_out, btn_out)),
            ("Гра", make_row(self.sav_game, btn_list)),
            ("Якщо є файл", self.sav_policy),
        ]))

        self.sav_install = QCheckBox("Встановити в папку ранера (-i / --install)")
        self.sav_install.setChecked(True)
        layout.addWidget(self.sav_install)

        btn_conv = make_button("Конвертувати сейви", self._run_saves_convert, "PrimaryBtn")
        self._register_binary_widget(btn_conv)
        layout.addWidget(btn_conv)

        self.sav_log = make_log("Результат конвертації або список ігор…")
        layout.addWidget(self.sav_log, 1)

        self._update_saves_placeholders()
        return scroll

    def _update_saves_placeholders(self):
        is_to_pc = self.sav_mode.currentIndex() == 0
        if is_to_pc:
            self.sav_in.setPlaceholderText("Шлях до Web JSON бекапу (gmvm-saves.json)")
            self.sav_out.setPlaceholderText("Опційно: папка виводу (ігнорується з -i)")
            self.sav_install.setEnabled(True)
        else:
            self.sav_in.setPlaceholderText("Порожньо = стандартна папка ранера (або папка)")
            self.sav_out.setPlaceholderText("Опційно: вихідний .json файл")
            self.sav_install.setEnabled(False)

    def _browse_saves_out(self):
        if self.sav_mode.currentIndex() == 0:
            self._browse_dir_into(self.sav_out, "Папка для ПК сейвів")
        else:
            self._browse_save_into(self.sav_out, "Зберегти Web JSON", "JSON (*.json)")

    def _run_saves_convert(self):
        is_to_pc = self.sav_mode.currentIndex() == 0
        args = ["saves", "to-pc" if is_to_pc else "to-web"]
        inp = self.sav_in.text().strip()
        if is_to_pc and not inp:
            self.sav_log.setPlainText("Обери JSON-бекап із веб-версії.")
            return
        if inp:
            args.append(inp)
        if not is_to_pc and not inp and not self.sav_game.text().strip():
            self.sav_log.setPlainText("Вкажи назву гри у полі --game (натисни 'Список (--list)', щоб побачити доступні).")
            return
        if self.sav_out.text().strip():
            args.extend(["-out", self.sav_out.text().strip()])
        if self.sav_game.text().strip():
            args.extend(["--game", self.sav_game.text().strip()])
        if is_to_pc and self.sav_install.isChecked():
            args.append("--install")
        if self.sav_policy.currentIndex() == 0:
            args.append("--skip-existing")
        else:
            args.append("--yes")
        self._run_cli_async(args, self.sav_log)

    # Sub-tab 2.3: Web Port Server (`gmvm serve`)
    def _build_serve_subtab(self) -> QWidget:
        scroll, layout = self._make_scroll_container()
        layout.addWidget(make_label(
            "Вбудований Rust HTTP-сервер для WASM-версії з автозавантаженням гри й перемикачем глав.",
            "MutedText", wrap=True,
        ))

        self.srv_game = QLineEdit()
        self.srv_game.setPlaceholderText("Опційно: папка або data.win")
        b_dir = make_button("Папка", lambda: self._browse_dir_into(self.srv_game, "Папка гри для веб-сервера"))
        b_file = make_button("Файл", lambda: self._browse_file_into(self.srv_game, "data.win", "GameMaker (*.win *.unx *.ios);;Усі (*)"))
        self.srv_host = QLineEdit("0.0.0.0")
        self.srv_port = QSpinBox()
        self.srv_port.setRange(1024, 65535)
        self.srv_port.setValue(8080)
        self.srv_port.setMinimumWidth(84)
        self.srv_webdir = QLineEdit()
        self.srv_webdir.setPlaceholderText("Опційно: web/ (автовизначення)")
        b_web = make_button("…", lambda: self._browse_dir_into(self.srv_webdir, "Папка web/"))

        layout.addLayout(make_form([
            ("Гра", make_row(self.srv_game, b_dir, b_file)),
            ("Host", make_row(self.srv_host, make_label("Port", "FieldLabel"), self.srv_port)),
            ("web/", make_row(self.srv_webdir, b_web)),
        ]))

        btn_row = QHBoxLayout()
        self.btn_srv_toggle = make_button("▶  Запустити веб-сервер", self._toggle_web_server, "PrimaryBtn")
        self._register_binary_widget(self.btn_srv_toggle)
        self.btn_srv_open = make_button(
            "Відкрити в браузері",
            lambda: QDesktopServices.openUrl(QUrl(f"http://127.0.0.1:{self.srv_port.value()}")),
        )
        self.btn_srv_open.setEnabled(False)
        btn_row.addWidget(self.btn_srv_toggle, 1)
        btn_row.addWidget(self.btn_srv_open)
        layout.addLayout(btn_row)

        self.srv_log = make_log("Лог веб-сервера gmvm serve…")
        layout.addWidget(self.srv_log, 1)
        return scroll

    def _toggle_web_server(self):
        if self.serve_proc is not None and self.serve_proc.state() != QProcess.ProcessState.NotRunning:
            self.serve_proc.terminate()
            if not self.serve_proc.waitForFinished(1200):
                self.serve_proc.kill()
            self.serve_proc = None
            self._set_server_ui_running(False)
            self.srv_log.appendPlainText("\n[Веб-сервер зупинено]")
            return

        args = ["serve"]
        if self.srv_game.text().strip():
            args.append(self.srv_game.text().strip())
        args.extend(["--host", self.srv_host.text().strip() or "0.0.0.0", "--port", str(self.srv_port.value())])
        if self.srv_webdir.text().strip():
            args.extend(["--web-dir", self.srv_webdir.text().strip()])

        self.srv_log.clear()
        self.srv_log.appendPlainText(f"$ gmvm {' '.join(args)}\n")
        proc = QProcess(self)
        proc.setProcessChannelMode(QProcess.ProcessChannelMode.MergedChannels)
        def on_server_output():
            self.srv_log.insertPlainText(bytes(proc.readAllStandardOutput()).decode("utf-8", errors="replace"))
            bar = self.srv_log.verticalScrollBar()
            bar.setValue(bar.maximum())

        proc.readyReadStandardOutput.connect(on_server_output)
        proc.finished.connect(lambda _c, _s: self._set_server_ui_running(False))
        proc.start(self.binary_path, args)
        self.serve_proc = proc
        self._set_server_ui_running(True)

    def _set_server_ui_running(self, running: bool):
        self.btn_srv_open.setEnabled(running)
        if running:
            self.btn_srv_toggle.setText("■  Зупинити сервер")
            self.btn_srv_toggle.setObjectName("DangerBtn")
        else:
            self.btn_srv_toggle.setText("▶  Запустити веб-сервер")
            self.btn_srv_toggle.setObjectName("PrimaryBtn")
        self.btn_srv_toggle.style().unpolish(self.btn_srv_toggle)
        self.btn_srv_toggle.style().polish(self.btn_srv_toggle)

    # Sub-tab 2.4: Pack & Archive Info
    def _build_pack_subtab(self) -> QWidget:
        scroll, layout = self._make_scroll_container()

        layout.addWidget(make_label("Чистий .zip для вебу (gmvm pack)", "Strong"))
        self.pack_dir = QLineEdit()
        self.pack_dir.setPlaceholderText("Папка гри (DELTARUNE/)")
        bp1 = make_button("…", lambda: self._browse_dir_into(self.pack_dir, "Папка гри"))
        self.pack_out = QLineEdit()
        self.pack_out.setPlaceholderText("Опційно: вихідний .zip")
        bp2 = make_button("…", lambda: self._browse_save_into(self.pack_out, "Зберегти .zip", "ZIP (*.zip)"))
        layout.addLayout(make_form([
            ("Гра", make_row(self.pack_dir, bp1)),
            ("Вихід", make_row(self.pack_out, bp2)),
        ]))
        btn_pack = make_button("Запакувати .zip", self._run_pack, "PrimaryBtn")
        self._register_binary_widget(btn_pack)
        layout.addWidget(btn_pack)

        layout.addWidget(make_divider())
        layout.addWidget(make_label("Інспекція архіву (gmvm info)", "Strong"))
        self.info_arc = QLineEdit()
        self.info_arc.setPlaceholderText("Шлях до data.win / game.unx")
        bi = make_button("…", lambda: self._browse_file_into(self.info_arc, "Архів гри", "GameMaker (*.win *.unx *.ios *.droid);;Усі (*)"))
        btn_info = make_button("Показати", self._run_info, tip="Чанки та версія архіву")
        self._register_binary_widget(btn_info)
        layout.addLayout(make_row(self.info_arc, bi, btn_info))

        self.pack_log = make_log("Вивід gmvm pack / gmvm info…")
        layout.addWidget(self.pack_log, 1)
        return scroll

    def _run_pack(self):
        d = self.pack_dir.text().strip()
        if not d:
            self.pack_log.setPlainText("Обери папку з грою.")
            return
        args = ["pack", d]
        if self.pack_out.text().strip():
            args.extend(["-o", self.pack_out.text().strip()])
        self._run_cli_async(args, self.pack_log)

    def _run_info(self):
        a = self.info_arc.text().strip()
        if not a:
            self.pack_log.setPlainText("Обери data.win / game.unx / game.ios.")
            return
        self._run_cli_async(["info", a], self.pack_log)

    # ── Tab 3: Bindings ───────────────────────────────────────────────────────
    def _build_bindings_tab(self) -> QWidget:
        wrapper = QWidget()
        vbox = QVBoxLayout(wrapper)
        vbox.setContentsMargins(0, 2, 0, 0)
        vbox.setSpacing(8)
        vbox.addWidget(make_label("Клавіші", "PageTitle"))
        vbox.addWidget(make_label(
            "Натисни клавішу справа, щоб перепризначити (Esc — скасувати, Del — зняти). "
            "Зміни діють у грі на льоту.", "MutedText", wrap=True,
        ))

        scroll, layout = self._make_scroll_container()
        layout.setSpacing(0)
        for action, label, desc in BINDING_META:
            item = QFrame()
            item.setObjectName("Row")
            row = QHBoxLayout(item)
            row.setContentsMargins(4, 8, 2, 9)
            row.setSpacing(8)
            left = QVBoxLayout()
            left.setSpacing(2)
            left.addWidget(make_label(label, "RowTitle"))
            left.addWidget(make_label(desc, "MutedText", wrap=True))
            row.addLayout(left, 1)

            btn = make_button(self.hotkeys.get(action, "None"), name="KeyBtn")
            btn.clicked.connect(lambda _checked=False, a=action: self._start_capture(a))
            self.key_buttons[action] = btn
            row.addWidget(btn)
            layout.addWidget(item)
        layout.addStretch(1)
        vbox.addWidget(scroll, 1)

        self.status_lbl = make_label("", "StatusLbl")
        footer = QHBoxLayout()
        footer.addWidget(self.status_lbl, 1)
        footer.addWidget(make_button("Скинути все", self._reset_bindings))
        vbox.addLayout(footer)
        vbox.addSpacing(4)
        return wrapper

    # ── Tab 4: Help (Clickable Command List -> Detail View) ───────────────────
    def _build_help_tab(self) -> QWidget:
        self.help_stack = QStackedWidget()

        list_scroll, list_layout = self._make_scroll_container()
        list_layout.setSpacing(0)
        list_layout.addWidget(make_label("Довідка", "PageTitle"))
        list_layout.addWidget(make_label("Обери команду, щоб побачити опис і прапорці.", "MutedText", wrap=True))
        list_layout.addSpacing(6)
        for entry in COMMANDS_HELP:
            list_layout.addWidget(ClickableRow(
                entry["cmd"], entry["short"], lambda e=entry: self._open_command_detail(e),
            ))
        list_layout.addStretch(1)
        self.help_stack.addWidget(list_scroll)

        detail_wrapper = QWidget()
        detail_vbox = QVBoxLayout(detail_wrapper)
        detail_vbox.setContentsMargins(0, 2, 0, 0)
        detail_vbox.setSpacing(8)
        back = make_button("← Усі команди", lambda: self.help_stack.setCurrentIndex(0), "LinkBtn")
        detail_vbox.addWidget(back, 0, Qt.AlignmentFlag.AlignLeft)
        self.detail_scroll, self.detail_layout = self._make_scroll_container()
        detail_vbox.addWidget(self.detail_scroll, 1)
        self.help_stack.addWidget(detail_wrapper)
        return self.help_stack

    def _open_command_detail(self, entry: dict):
        while self.detail_layout.count():
            item = self.detail_layout.takeAt(0)
            w = item.widget()
            if w is not None:
                w.deleteLater()

        def add(text: str, name: str, selectable: bool = False):
            lbl = make_label(text, name, wrap=True)
            if selectable:
                lbl.setTextInteractionFlags(Qt.TextInteractionFlag.TextSelectableByMouse)
            self.detail_layout.addWidget(lbl)

        add(entry["cmd"], "PageTitle")
        add(entry["syntax"], "CmdCode", True)
        add(entry["desc"], "FieldLabel")
        if entry.get("options"):
            add("Опції та прапорці", "SectionTitle")
            for flag, fdesc in entry["options"]:
                add(flag, "OptFlag", True)
                add(fdesc, "MutedText")
        if entry.get("examples"):
            add("Приклади", "SectionTitle")
            for ex in entry["examples"]:
                add(ex, "CmdCode", True)

        self.detail_layout.addStretch(1)
        self.detail_scroll.verticalScrollBar().setValue(0)
        self.help_stack.setCurrentIndex(1)

    # ── Tab 5: About ──────────────────────────────────────────────────────────
    def _build_about_tab(self) -> QWidget:
        scroll, layout = self._make_scroll_container()
        layout.setContentsMargins(0, 20, 10, 8)
        layout.setSpacing(12)

        logo_path = ASSETS / "gmvm_logo.svg"
        if QSvgWidget is not None and logo_path.is_file():
            svg = QSvgWidget(str(logo_path))
            svg.setFixedSize(QSize(288, 90))
            layout.addWidget(svg, 0, Qt.AlignmentFlag.AlignHCenter)
        else:
            fallback = make_label("gmvm-rs", "BrandAccent")
            fallback.setAlignment(Qt.AlignmentFlag.AlignCenter)
            layout.addWidget(fallback)

        ver = make_label(f"v27.1.1 (stable release) · {QT_BINDING}", "MutedText")
        ver.setAlignment(Qt.AlignmentFlag.AlignCenter)
        layout.addWidget(ver)
        layout.addWidget(make_divider())
        layout.addWidget(make_label(
            "• Нативний Rust VM для GameMaker Studio 2 (DELTARUNE Ch1–Ch5)\n"
            "• Бекенди: wgpu / SDL2 Hardware / WebAssembly (WebGPU + WebGL)\n"
            "• Декомпілятор GML (LTS 2026), веб-сервер, пакувальник і конвертор сейвів\n"
            "• Qt6 лаунчер та бокова панель поверх гри",
            "FieldLabel", wrap=True,
        ))
        layout.addWidget(make_label("Конфіги", "SectionTitle"))
        cfg_lbl = make_label(str(config_dir()), "CmdCode", wrap=True)
        cfg_lbl.setTextInteractionFlags(Qt.TextInteractionFlag.TextSelectableByMouse)
        layout.addWidget(cfg_lbl)
        layout.addStretch(1)
        return scroll

    def _start_capture(self, action: str):
        if self.capturing_action:
            old_btn = self.key_buttons[self.capturing_action]
            old_btn.setProperty("capturing", False)
            old_btn.setText(self.hotkeys.get(self.capturing_action, "None"))
            old_btn.style().unpolish(old_btn)
            old_btn.style().polish(old_btn)

        self.capturing_action = action
        btn = self.key_buttons[action]
        btn.setProperty("capturing", True)
        btn.setText("...")
        btn.style().unpolish(btn)
        btn.style().polish(btn)
        self.status_lbl.setText("Натисни клавішу...")
        self.grabKeyboard()

    def _finish_capture(self, new_key: str | None):
        if not self.capturing_action:
            return
        self.releaseKeyboard()
        action = self.capturing_action
        self.capturing_action = None
        btn = self.key_buttons[action]
        btn.setProperty("capturing", False)
        if new_key is not None:
            self.hotkeys[action] = new_key
            save_hotkeys(self.hotkeys)
            self.status_lbl.setText(f"Збережено: {new_key}")
        else:
            self.status_lbl.setText("Скасовано")
        btn.setText(self.hotkeys.get(action, "None"))
        btn.style().unpolish(btn)
        btn.style().polish(btn)

    def _reset_bindings(self):
        if self.capturing_action:
            self._finish_capture(None)
        self.hotkeys = dict(DEFAULT_HOTKEYS)
        save_hotkeys(self.hotkeys)
        for action, btn in self.key_buttons.items():
            btn.setText(self.hotkeys[action])
        self.status_lbl.setText("Скинуто")

    def event(self, event):
        # Qt віддає Tab навігації фокусом ще до keyPressEvent.
        if event.type() == QEvent.Type.KeyPress and self.capturing_action and event.key() == Qt.Key.Key_Tab:
            self._finish_capture("Tab")
            return True
        return super().event(event)

    def keyPressEvent(self, event: QKeyEvent):
        if self.capturing_action:
            if event.key() == Qt.Key.Key_Escape:
                self._finish_capture(None)
                return
            if event.key() == Qt.Key.Key_Delete:
                self._finish_capture("None")
                return
            name = qt_key_to_name(event.key())
            if name:
                self._finish_capture(name)
            return
        if event.key() == Qt.Key.Key_Escape:
            self._quit_app()
            return
        super().keyPressEvent(event)

    def mousePressEvent(self, event):
        if event.button() == Qt.MouseButton.LeftButton:
            self._drag_pos = event.globalPosition().toPoint() - self.frameGeometry().topLeft()
            event.accept()

    def mouseMoveEvent(self, event):
        if self._drag_pos is not None and event.buttons() & Qt.MouseButton.LeftButton:
            self.move(event.globalPosition().toPoint() - self._drag_pos)
            event.accept()

    def mouseReleaseEvent(self, event):
        self._drag_pos = None
        super().mouseReleaseEvent(event)


def main():
    signal.signal(signal.SIGINT, signal.SIG_DFL)
    parser = argparse.ArgumentParser(description="gmvm-rs Qt6 Side Overlay & Launcher")
    parser.add_argument("--game", default="", help="Active game title")
    parser.add_argument("--binary", default="", help="Path to compiled gmvm CLI binary")
    parser.add_argument("--room", default="", help="Current room name")
    args = parser.parse_args()

    app = QApplication(sys.argv)
    app.setQuitOnLastWindowClosed(True)
    app.setStyle("Fusion")
    win = GmvmOverlay(game_title=args.game, cli_binary=args.binary, room_name=args.room)
    win.show()
    win.prompt_binary_if_missing()
    sys.exit(app.exec())


if __name__ == "__main__":
    main()
