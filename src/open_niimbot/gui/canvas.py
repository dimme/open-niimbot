"""The drawing area: shows the rendered label and lets elements be moved."""

from __future__ import annotations

from PIL import Image
from PySide6.QtCore import QPointF, QRectF, QSize, Qt, Signal
from PySide6.QtGui import QColor, QImage, QKeyEvent, QMouseEvent, QPainter, QPen
from PySide6.QtWidgets import QSizePolicy, QWidget

from ..errors import LabelError
from ..label import Element, Label
from ..printer import HEAD_DOTS
from ..render import DOTS_PER_MM, render

PADDING = 24
HANDLE = 10
MIN_SIZE = 1.0
ACCENT = QColor("#0a84ff")
BROKEN = QColor("#d93025")


def to_qimage(image: Image.Image) -> QImage:
    grey = image.convert("L")
    # copy() makes Qt own the pixels, the bytes object goes away.
    return QImage(
        grey.tobytes(), grey.width, grey.height, grey.width, QImage.Format.Format_Grayscale8
    ).copy()


class Canvas(QWidget):
    selected = Signal(object)  # Element or None
    edited = Signal()  # an element was moved or resized
    edit_finished = Signal()  # the mouse or key was released
    problem = Signal(str)  # why the label cannot be drawn, or ""

    def __init__(self) -> None:
        super().__init__()
        self.setFocusPolicy(Qt.FocusPolicy.StrongFocus)
        self.setMouseTracking(True)
        self.setSizePolicy(QSizePolicy.Policy.Expanding, QSizePolicy.Policy.Expanding)
        self.label = Label()
        self.selection: Element | None = None
        self._image = QImage()
        self._broken: list[Element] = []
        self._drag: tuple[str, QPointF, tuple[float, float, float, float]] | None = None

    def sizeHint(self) -> QSize:
        return QSize(640, 420)

    def show_label(self, label: Label) -> None:
        self.label = label
        self.select(None)
        self.redraw()

    def redraw(self) -> None:
        """Render again. Elements that cannot be drawn are outlined in red."""
        preview = self.label.fill_samples()
        self._broken, message = [], ""
        try:
            image = render(preview)
        except LabelError:
            drawable = []
            for original, element in zip(self.label.elements, preview.elements, strict=True):
                preview.elements = [element]
                try:
                    render(preview)
                    drawable.append(element)
                except LabelError as error:
                    self._broken.append(original)
                    message = message or str(error)
            preview.elements = drawable
            image = render(preview)
        self._image = to_qimage(image)
        self.problem.emit(message)
        self.update()

    def select(self, element: Element | None) -> None:
        if element is not self.selection:
            self.selection = element
            self.selected.emit(element)
            self.update()

    # Geometry

    def _scale(self) -> float:
        """Screen pixels per millimetre."""
        room_x = max(1, self.width() - 2 * PADDING) / self.label.width
        room_y = max(1, self.height() - 2 * PADDING) / self.label.height
        return min(room_x, room_y)

    def _paper(self) -> QRectF:
        scale = self._scale()
        width, height = self.label.width * scale, self.label.height * scale
        return QRectF((self.width() - width) / 2, (self.height() - height) / 2, width, height)

    def _box(self, element: Element) -> QRectF:
        paper, scale = self._paper(), self._scale()
        return QRectF(
            paper.x() + element.x * scale,
            paper.y() + element.y * scale,
            element.w * scale,
            element.h * scale,
        )

    def _handle(self, element: Element) -> QRectF:
        corner = self._box(element).bottomRight()
        return QRectF(corner.x() - HANDLE / 2, corner.y() - HANDLE / 2, HANDLE, HANDLE)

    def _element_at(self, point: QPointF) -> Element | None:
        for element in reversed(self.label.elements):
            if self._box(element).adjusted(-3, -3, 3, 3).contains(point):
                return element
        return None

    # Painting

    def paintEvent(self, _event) -> None:
        painter = QPainter(self)
        painter.fillRect(self.rect(), self.palette().window().color().darker(108))
        paper = self._paper()
        painter.drawImage(paper, self._image)

        # The strips outside the print head stay blank.
        excess = (self.label.width - HEAD_DOTS / DOTS_PER_MM) / 2
        if excess > 0:
            strip = excess * self._scale()
            shade = QColor(217, 48, 37, 40)
            painter.fillRect(QRectF(paper.x(), paper.y(), strip, paper.height()), shade)
            painter.fillRect(
                QRectF(paper.right() - strip, paper.y(), strip, paper.height()), shade
            )

        for element in self._broken:
            painter.setPen(QPen(BROKEN, 1.5, Qt.PenStyle.DashLine))
            painter.drawRect(self._box(element))
        if self.selection:
            painter.setPen(QPen(ACCENT, 1.5))
            painter.drawRect(self._box(self.selection))
            painter.fillRect(self._handle(self.selection), ACCENT)

    # Mouse and keyboard

    def mousePressEvent(self, event: QMouseEvent) -> None:
        if event.button() != Qt.MouseButton.LeftButton:
            return
        point = event.position()
        grab = HANDLE / 2
        if self.selection and self._handle(self.selection).adjusted(
            -grab, -grab, grab, grab
        ).contains(point):
            mode = "resize"
        else:
            # Clicking inside the selection keeps it, even below another element.
            if not (self.selection and self._box(self.selection).contains(point)):
                self.select(self._element_at(point))
            mode = "move"
        if self.selection:
            e = self.selection
            self._drag = (mode, point, (e.x, e.y, e.w, e.h))

    def mouseMoveEvent(self, event: QMouseEvent) -> None:
        point = event.position()
        if not self._drag or not self.selection:
            over_handle = self.selection and self._handle(self.selection).contains(point)
            self.setCursor(
                Qt.CursorShape.SizeFDiagCursor
                if over_handle
                else Qt.CursorShape.SizeAllCursor
                if self._element_at(point)
                else Qt.CursorShape.ArrowCursor
            )
            return
        mode, start, (x, y, w, h) = self._drag
        delta = (point - start) / self._scale()
        free = bool(event.modifiers() & Qt.KeyboardModifier.AltModifier)
        grid = 1 / DOTS_PER_MM if free else 0.5

        def snap(value: float) -> float:
            return round(value / grid) * grid

        e = self.selection
        before = (e.x, e.y, e.w, e.h)
        if mode == "move":
            # Keep a corner on the label so elements cannot get lost.
            e.x = min(max(snap(x + delta.x()), 1 - w), self.label.width - 1)
            e.y = min(max(snap(y + delta.y()), 1 - h), self.label.height - 1)
        else:
            e.w = min(max(snap(w + delta.x()), MIN_SIZE), 2 * self.label.width)
            e.h = min(max(snap(h + delta.y()), MIN_SIZE), 2 * self.label.height)
        if before != (e.x, e.y, e.w, e.h):
            self.redraw()
            self.edited.emit()

    def mouseReleaseEvent(self, event: QMouseEvent) -> None:
        if event.button() == Qt.MouseButton.LeftButton and self._drag:
            self._drag = None
            self.edit_finished.emit()

    def keyPressEvent(self, event: QKeyEvent) -> None:
        steps = {
            Qt.Key.Key_Left: (-1, 0),
            Qt.Key.Key_Right: (1, 0),
            Qt.Key.Key_Up: (0, -1),
            Qt.Key.Key_Down: (0, 1),
        }
        step = steps.get(Qt.Key(event.key()))
        if step and self.selection:
            size = 1.0 if event.modifiers() & Qt.KeyboardModifier.ShiftModifier else 0.25
            self.selection.x += step[0] * size
            self.selection.y += step[1] * size
            self.redraw()
            self.edited.emit()
            self.edit_finished.emit()
        elif event.key() == Qt.Key.Key_Escape:
            self.select(None)
        else:
            super().keyPressEvent(event)
