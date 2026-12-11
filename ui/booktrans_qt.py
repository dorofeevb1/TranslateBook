"""Qt 6 UI for `booktrans`.

The window lists the books in a folder, lets the user tick the ones to translate,
and runs the Rust binary for each of them, one after another. Progress is read
from the `.state.json` file the engine writes after every finished chunk, so the
bar moves while the process is still running.

Run: py ui\\booktrans_qt.py
"""

from __future__ import annotations

import argparse
import json
import os
import sys
import time
from datetime import datetime
from pathlib import Path

from PySide6.QtCore import QProcess, Qt, QThread, QTimer, Signal
from PySide6.QtGui import QFont
from PySide6.QtWidgets import (
    QAbstractItemView,
    QApplication,
    QCheckBox,
    QComboBox,
    QFileDialog,
    QFormLayout,
    QGridLayout,
    QGroupBox,
    QHBoxLayout,
    QHeaderView,
    QLabel,
    QLineEdit,
    QMainWindow,
    QMessageBox,
    QPlainTextEdit,
    QProgressBar,
    QPushButton,
    QSpinBox,
    QTableWidget,
    QTableWidgetItem,
    QVBoxLayout,
    QWidget,
)

BOOK_SUFFIXES = {".epub", ".pdf", ".md", ".txt"}
REPO_ROOT = Path(__file__).resolve().parent.parent


def find_engine(repo: Path) -> Path:
    """Returns the engine binary: next to this executable first, then the repo build."""
    candidates: list[Path] = []
    if getattr(sys, "frozen", False):
        candidates.append(Path(sys.executable).resolve().parent / "booktrans.exe")
    candidates += [
        repo / "target" / "release" / "booktrans.exe",
        repo / "target" / "debug" / "booktrans.exe",
    ]
    existing = [path for path in candidates if path.is_file()]
    if not existing:
        raise FileNotFoundError(
            "booktrans.exe не найден. Соберите его: cargo build --release"
        )
    return max(existing, key=lambda path: path.stat().st_mtime)


def default_folder() -> Path:
    """Folder offered first: the Telegram download cache, else Downloads."""
    home = Path.home()
    for candidate in (home / "Downloads" / "Telegram Desktop", home / "Downloads"):
        if candidate.is_dir():
            return candidate
    return home


def human_size(size: int) -> str:
    """Formats bytes for the table."""
    value = float(size)
    for unit in ("Б", "КБ", "МБ", "ГБ"):
        if value < 1024 or unit == "ГБ":
            return f"{value:.0f} {unit}" if unit == "Б" else f"{value:.1f} {unit}"
        value /= 1024
    return f"{size} Б"


def output_for(source: Path, output_dir: Path) -> Path:
    """EPUB stays EPUB, everything else becomes Markdown."""
    suffix = ".ru.epub" if source.suffix.lower() == ".epub" else ".ru.md"
    return output_dir / f"{source.stem}{suffix}"


class FileRow:
    """One row of the source table."""

    def __init__(self, path: Path, size: int) -> None:
        self.path = path
        self.size = size


class TranslationWorker(QThread):
    """Translates the chosen books sequentially, one engine process at a time."""

    started_job = Signal(int)
    progress = Signal(int, int, int)  # row, done, total
    log_line = Signal(str)
    finished_job = Signal(int, bool, str)
    all_done = Signal()

    def __init__(self, engine: Path, jobs: list[tuple[Path, Path]], options: dict) -> None:
        super().__init__()
        self._engine = engine
        self._jobs = jobs
        self._options = options
        self._process: QProcess | None = None
        self._stopped = False

    def stop(self) -> None:
        self._stopped = True
        process = self._process
        if process is not None and process.state() != QProcess.ProcessState.NotRunning:
            process.kill()

    def run(self) -> None:  # noqa: D401 - QThread entry point
        for row, (source, target) in enumerate(self._jobs):
            if self._stopped:
                self.finished_job.emit(row, False, "остановлено")
                continue
            self.started_job.emit(row)
            self._run_one(row, source, target)
            pause = int(self._options.get("pause_ms") or 0)
            if pause and row + 1 < len(self._jobs):
                time.sleep(pause / 1000)
        self.all_done.emit()

    def _run_one(self, row: int, source: Path, target: Path) -> None:
        arguments = self._arguments(source, target)
        self.log_line.emit(f"$ booktrans {' '.join(arguments)}")
        process = QProcess()
        self._process = process
        process.setProgram(str(self._engine))
        process.setArguments(arguments)
        process.setProcessChannelMode(QProcess.ProcessChannelMode.MergedChannels)
        process.start()
        if not process.waitForStarted(10_000):
            self.finished_job.emit(row, False, "движок не запустился")
            return

        state_file = target.with_name(target.name + ".state.json")
        collected = []
        while process.state() != QProcess.ProcessState.NotRunning:
            if self._stopped:
                process.kill()
                break
            if process.waitForFinished(400):
                break
            chunk = bytes(process.readAllStandardOutput()).decode("utf-8", "replace")
            if chunk:
                collected.append(chunk)
                for line in chunk.splitlines():
                    if line.strip():
                        self.log_line.emit(line.strip())
            self._emit_progress(row, state_file)

        tail = bytes(process.readAllStandardOutput()).decode("utf-8", "replace")
        if tail:
            collected.append(tail)
            for line in tail.splitlines():
                if line.strip():
                    self.log_line.emit(line.strip())

        ok = process.exitStatus() == QProcess.ExitStatus.NormalExit and process.exitCode() == 0
        if self._stopped:
            message = "остановлено пользователем"
            ok = False
        elif ok:
            message = str(target)
        else:
            message = "ошибка, смотрите лог"
        self._emit_progress(row, state_file)
        self.finished_job.emit(row, ok, message)

    def _emit_progress(self, row: int, state_file: Path) -> None:
        try:
            data = json.loads(state_file.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            return
        total = int(data.get("total_chunks") or 0)
        done = len(data.get("translations") or {})
        if total:
            self.progress.emit(row, done, total)

    def _arguments(self, source: Path, target: Path) -> list[str]:
        options = self._options
        arguments = [
            "--input", str(source),
            "--output", str(target),
            "--from", "en",
            "--to", "ru",
            "--chunk-chars", str(options["chunk_chars"]),
            "--concurrency", str(options["concurrency"]),
            "--retries", "8",
            "--temperature", "0.0",
        ]
        if options["dry_run"]:
            arguments.append("--dry-run")
        else:
            arguments += ["--model", options["model"], "--base-url", options["base_url"]]
            if options["reasoning_effort"]:
                arguments += ["--reasoning-effort", options["reasoning_effort"]]
        if options["glossary"]:
            arguments += ["--glossary", options["glossary"]]
        if options["skip_frontmatter"]:
            arguments.append("--skip-frontmatter")
        if options["translate_code"]:
            arguments.append("--translate-code")
        return arguments


class MainWindow(QMainWindow):
    """Main window: source list, options, queue, log."""

    def __init__(self, engine: Path, args: argparse.Namespace | None = None) -> None:
        super().__init__()
        self._engine = engine
        self._args = args
        self._rows: list[FileRow] = []
        self._worker: TranslationWorker | None = None
        self._started_once = False
        self.setWindowTitle("booktrans — перевод книг")
        self.resize(1120, 780)
        self._build_ui()
        self._folder.setText(str(getattr(args, "folder", None) or default_folder()))
        self._output.setText(
            str(getattr(args, "output_dir", None) or (Path.home() / "Books" / "ru"))
        )
        self.scan()
        self._apply_cli()

    def _build_ui(self) -> None:
        central = QWidget()
        layout = QVBoxLayout(central)
        layout.setContentsMargins(14, 12, 14, 12)
        layout.setSpacing(10)

        folder_box = QGroupBox("Книги")
        folder_layout = QVBoxLayout(folder_box)
        row = QHBoxLayout()
        self._folder = QLineEdit()
        browse = QPushButton("Обзор…")
        browse.clicked.connect(self._browse_folder)
        rescan = QPushButton("Показать")
        rescan.clicked.connect(self.scan)
        select_all = QPushButton("Выбрать все")
        select_all.clicked.connect(lambda: self._set_all(True))
        select_none = QPushButton("Снять все")
        select_none.clicked.connect(lambda: self._set_all(False))
        row.addWidget(self._folder, 1)
        row.addWidget(browse)
        row.addWidget(rescan)
        row.addWidget(select_all)
        row.addWidget(select_none)
        folder_layout.addLayout(row)

        self._table = QTableWidget(0, 5)
        self._table.setHorizontalHeaderLabels(["", "Книга", "Тип", "Размер", "Изменён"])
        self._table.verticalHeader().setVisible(False)
        self._table.setSelectionMode(QAbstractItemView.SelectionMode.NoSelection)
        self._table.setEditTriggers(QAbstractItemView.EditTrigger.NoEditTriggers)
        header = self._table.horizontalHeader()
        header.setSectionResizeMode(0, QHeaderView.ResizeMode.Fixed)
        self._table.setColumnWidth(0, 34)
        header.setSectionResizeMode(1, QHeaderView.ResizeMode.Stretch)
        for column in (2, 3, 4):
            header.setSectionResizeMode(column, QHeaderView.ResizeMode.ResizeToContents)
        self._table.setMinimumHeight(220)
        folder_layout.addWidget(self._table)
        layout.addWidget(folder_box)

        options_box = QGroupBox("Параметры перевода")
        form = QGridLayout(options_box)
        self._model = QLineEdit("truerouter/deepseek/deepseek-v4.1-flash-1017")
        self._base_url = QLineEdit("https://llm.trueconf.com/v1")
        self._reasoning = QComboBox()
        self._reasoning.addItems(["none", "low", "medium", "по умолчанию"])
        self._chunk = QSpinBox()
        self._chunk.setRange(200, 20_000)
        self._chunk.setSingleStep(200)
        self._chunk.setValue(2000)
        self._concurrency = QSpinBox()
        self._concurrency.setRange(1, 8)
        self._concurrency.setValue(3)
        self._glossary = QLineEdit()
        glossary_browse = QPushButton("…")
        glossary_browse.setFixedWidth(34)
        glossary_browse.clicked.connect(self._browse_glossary)
        self._output = QLineEdit()
        output_browse = QPushButton("…")
        output_browse.setFixedWidth(34)
        output_browse.clicked.connect(self._browse_output)

        form.addWidget(QLabel("Модель"), 0, 0)
        form.addWidget(self._model, 0, 1, 1, 3)
        form.addWidget(QLabel("base URL"), 1, 0)
        form.addWidget(self._base_url, 1, 1, 1, 3)
        form.addWidget(QLabel("reasoning"), 2, 0)
        form.addWidget(self._reasoning, 2, 1)
        form.addWidget(QLabel("символов в запросе"), 2, 2)
        form.addWidget(self._chunk, 2, 3)
        form.addWidget(QLabel("параллельно"), 3, 0)
        form.addWidget(self._concurrency, 3, 1)
        form.addWidget(QLabel("глоссарий"), 3, 2)
        glossary_row = QHBoxLayout()
        glossary_row.addWidget(self._glossary, 1)
        glossary_row.addWidget(glossary_browse)
        form.addLayout(glossary_row, 3, 3)
        form.addWidget(QLabel("папка результата"), 4, 0)
        form.addWidget(self._output, 4, 1, 1, 2)
        form.addWidget(output_browse, 4, 3)

        flags = QHBoxLayout()
        self._skip_frontmatter = QCheckBox("без обложки и оглавления")
        self._translate_code = QCheckBox("переводить код")
        self._dry_run = QCheckBox("dry-run (эхо, без сети)")
        flags.addWidget(self._skip_frontmatter)
        flags.addWidget(self._translate_code)
        flags.addWidget(self._dry_run)
        flags.addStretch(1)
        self._start = QPushButton("Начать перевод")
        self._start.setDefault(True)
        self._start.clicked.connect(self.start)
        self._stop = QPushButton("Остановить")
        self._stop.setEnabled(False)
        self._stop.clicked.connect(self.stop)
        flags.addWidget(self._start)
        flags.addWidget(self._stop)
        form.addLayout(flags, 5, 0, 1, 4)
        layout.addWidget(options_box)

        queue_box = QGroupBox("Очередь")
        queue_layout = QVBoxLayout(queue_box)
        self._queue = QTableWidget(0, 3)
        self._queue.setHorizontalHeaderLabels(["Книга", "Прогресс", "Результат"])
        self._queue.verticalHeader().setVisible(False)
        self._queue.setEditTriggers(QAbstractItemView.EditTrigger.NoEditTriggers)
        queue_header = self._queue.horizontalHeader()
        queue_header.setSectionResizeMode(0, QHeaderView.ResizeMode.Stretch)
        queue_header.setSectionResizeMode(1, QHeaderView.ResizeMode.Fixed)
        self._queue.setColumnWidth(1, 220)
        queue_header.setSectionResizeMode(2, QHeaderView.ResizeMode.ResizeToContents)
        self._queue.setMinimumHeight(140)
        queue_layout.addWidget(self._queue)
        layout.addWidget(queue_box)

        log_box = QGroupBox("Лог")
        log_layout = QVBoxLayout(log_box)
        self._log = QPlainTextEdit()
        self._log.setReadOnly(True)
        self._log.setFont(QFont("Consolas", 9))
        self._log.setMaximumBlockCount(2000)
        log_layout.addWidget(self._log)
        layout.addWidget(log_box, 1)

        self.setCentralWidget(central)
        self._status = QLabel("готов")
        self.statusBar().addWidget(self._status)

    def _apply_cli(self) -> None:
        """Applies the headless switches used by the smoke run."""
        args = self._args
        if args is None:
            return
        if getattr(args, "dry_run", False):
            self._dry_run.setChecked(True)
        names = {name.strip() for name in (getattr(args, "select", "") or "").split(",") if name.strip()}
        for row, file_row in enumerate(self._rows):
            item = self._table.item(row, 0)
            if item is not None and (not names or file_row.path.name in names):
                item.setCheckState(Qt.CheckState.Checked)
        if getattr(args, "glossary", None):
            self._glossary.setText(str(args.glossary))
        if getattr(args, "chunk_chars", None):
            self._chunk.setValue(int(args.chunk_chars))
        if getattr(args, "concurrency", None):
            self._concurrency.setValue(int(args.concurrency))
        if getattr(args, "auto_start", False):
            QTimer.singleShot(800, self.start)
        if getattr(args, "exit_when_done", False):
            # Safety net for "nothing to do" (no selection, missing key, ...).
            QTimer.singleShot(30_000, self._finish_if_idle)

    def _finish_if_idle(self) -> None:
        """Closes the window when the queue never started."""
        if self._worker is None:
            self._finish_cli()

    def _finish_cli(self) -> None:
        screenshot = getattr(self._args, "screenshot", None) if self._args else None
        if screenshot:
            self.grab().save(str(screenshot))
        if getattr(self._args, "exit_when_done", False):
            QTimer.singleShot(600, self.close)

    def _browse_folder(self) -> None:
        folder = QFileDialog.getExistingDirectory(self, "Папка с книгами", self._folder.text())
        if folder:
            self._folder.setText(folder)
            self.scan()

    def _browse_glossary(self) -> None:
        path, _ = QFileDialog.getOpenFileName(
            self, "Глоссарий", str(REPO_ROOT / "glossaries"), "Текст (*.txt)"
        )
        if path:
            self._glossary.setText(path)

    def _browse_output(self) -> None:
        folder = QFileDialog.getExistingDirectory(self, "Папка результата", self._output.text())
        if folder:
            self._output.setText(folder)

    def scan(self) -> None:
        """Fills the table with the books found in the chosen folder."""
        root = Path(self._folder.text()).expanduser()
        self._rows.clear()
        self._table.setRowCount(0)
        if not root.is_dir():
            self._status.setText(f"папка не найдена: {root}")
            return
        found: list[Path] = []
        for path in sorted(root.rglob("*")):
            if len(path.relative_to(root).parts) > 3:
                continue
            if path.is_file() and path.suffix.lower() in BOOK_SUFFIXES:
                found.append(path)
        for path in found:
            row = self._table.rowCount()
            self._table.insertRow(row)
            check = QTableWidgetItem()
            check.setFlags(Qt.ItemFlag.ItemIsUserCheckable | Qt.ItemFlag.ItemIsEnabled)
            check.setCheckState(Qt.CheckState.Unchecked)
            self._table.setItem(row, 0, check)
            self._table.setItem(row, 1, QTableWidgetItem(path.name))
            self._table.setItem(row, 2, QTableWidgetItem(path.suffix.lstrip(".").upper()))
            size = path.stat().st_size
            self._table.setItem(row, 3, QTableWidgetItem(human_size(size)))
            self._table.setItem(row, 4, QTableWidgetItem(self._modified(path)))
            self._rows.append(FileRow(path, size))
        self._status.setText(f"книг найдено: {len(self._rows)}")

    @staticmethod
    def _modified(path: Path) -> str:
        """Local modification date, best effort."""
        try:
            stamp = datetime.fromtimestamp(path.stat().st_mtime)
        except OSError:
            return ""
        return stamp.strftime("%d.%m.%Y")

    def _set_all(self, checked: bool) -> None:
        for row in range(self._table.rowCount()):
            self._table.item(row, 0).setCheckState(
                Qt.CheckState.Checked if checked else Qt.CheckState.Unchecked
            )

    def _selected(self) -> list[Path]:
        return [
            self._rows[row].path
            for row in range(self._table.rowCount())
            if self._table.item(row, 0).checkState() == Qt.CheckState.Checked
        ]

    def _options(self) -> dict:
        reasoning = self._reasoning.currentText()
        return {
            "model": self._model.text().strip(),
            "base_url": self._base_url.text().strip(),
            "reasoning_effort": "" if reasoning == "по умолчанию" else reasoning,
            "chunk_chars": self._chunk.value(),
            "concurrency": self._concurrency.value(),
            "glossary": self._glossary.text().strip(),
            "skip_frontmatter": self._skip_frontmatter.isChecked(),
            "translate_code": self._translate_code.isChecked(),
            "dry_run": self._dry_run.isChecked(),
            "pause_ms": int(getattr(self._args, "pause_ms", 0) or 0) if self._args else 0,
        }

    def start(self) -> None:
        """Queues the ticked books and starts the worker."""
        if self._worker is not None:
            return
        selected = self._selected()
        if not selected:
            QMessageBox.information(self, "booktrans", "Отметь хотя бы одну книгу")
            return
        options = self._options()
        if not options["dry_run"] and not (
            os.environ.get("BOOKTRANS_API_KEY") or os.environ.get("OPENAI_API_KEY")
        ):
            QMessageBox.warning(
                self,
                "booktrans",
                "Переменная BOOKTRANS_API_KEY не задана.\n"
                "Запустите приложение из сессии, где ключ выставлен, "
                "или включите dry-run.",
            )
            return

        output_dir = Path(self._output.text()).expanduser()
        output_dir.mkdir(parents=True, exist_ok=True)
        jobs = [(path, output_for(path, output_dir)) for path in selected]

        self._queue.setRowCount(0)
        for path, _ in jobs:
            row = self._queue.rowCount()
            self._queue.insertRow(row)
            self._queue.setItem(row, 0, QTableWidgetItem(path.name))
            bar = QProgressBar()
            bar.setRange(0, 100)
            bar.setValue(0)
            bar.setTextVisible(True)
            self._queue.setCellWidget(row, 1, bar)
            self._queue.setItem(row, 2, QTableWidgetItem("в очереди"))

        worker = TranslationWorker(self._engine, jobs, options)
        worker.started_job.connect(self._on_started)
        worker.progress.connect(self._on_progress)
        worker.log_line.connect(self._log.appendPlainText)
        worker.finished_job.connect(self._on_finished)
        worker.all_done.connect(self._on_all_done)
        self._worker = worker
        self._started_once = True
        self._start.setEnabled(False)
        self._stop.setEnabled(True)
        self._status.setText(f"перевожу {len(jobs)} книг(и)")
        worker.start()

    def stop(self) -> None:
        """Stops the running translation after the current process is killed."""
        if self._worker is not None:
            self._worker.stop()
            self._status.setText("останавливаю…")

    def _on_started(self, row: int) -> None:
        self._queue.setItem(row, 2, QTableWidgetItem("перевод…"))

    def _on_progress(self, row: int, done: int, total: int) -> None:
        bar = self._queue.cellWidget(row, 1)
        if isinstance(bar, QProgressBar) and total:
            bar.setValue(int(done * 100 / total))
            bar.setFormat(f"{done}/{total}")

    def _on_finished(self, row: int, ok: bool, message: str) -> None:
        item = QTableWidgetItem(message if ok else f"ошибка: {message}")
        self._queue.setItem(row, 2, item)
        bar = self._queue.cellWidget(row, 1)
        if isinstance(bar, QProgressBar):
            bar.setValue(100 if ok else bar.value())

    def _on_all_done(self) -> None:
        self._worker = None
        self._start.setEnabled(True)
        self._stop.setEnabled(False)
        self._status.setText("готово")
        if self._args is not None and getattr(self._args, "exit_when_done", False):
            QTimer.singleShot(300, self._finish_cli)


def parse_args(argv: list[str]) -> argparse.Namespace:
    """Command line switches for the window and for the smoke run."""
    parser = argparse.ArgumentParser(description="booktrans Qt UI")
    parser.add_argument("--folder", help="folder with books to list")
    parser.add_argument("--output-dir", dest="output_dir", help="where translations go")
    parser.add_argument("--select", default="", help="comma-separated file names to tick")
    parser.add_argument("--glossary", default="")
    parser.add_argument("--chunk-chars", dest="chunk_chars", type=int)
    parser.add_argument("--concurrency", type=int)
    parser.add_argument("--dry-run", dest="dry_run", action="store_true")
    parser.add_argument("--auto-start", dest="auto_start", action="store_true")
    parser.add_argument("--exit-when-done", dest="exit_when_done", action="store_true")
    parser.add_argument("--pause-ms", dest="pause_ms", type=int, default=0)
    parser.add_argument("--screenshot", help="PNG saved by the window before exit")
    return parser.parse_args(argv)


def main() -> int:
    """Starts the window."""
    args = parse_args(sys.argv[1:])
    app = QApplication([sys.argv[0]])
    app.setApplicationName("booktrans")
    try:
        engine = find_engine(REPO_ROOT)
    except FileNotFoundError as error:
        QMessageBox.critical(None, "booktrans", str(error))
        return 1
    window = MainWindow(engine, args)
    window.show()
    return app.exec()


if __name__ == "__main__":
    sys.exit(main())