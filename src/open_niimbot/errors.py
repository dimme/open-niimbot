"""Errors shown to users. Every error has a stable code for API clients."""


class NiimbotError(Exception):
    code = "error"


class PrinterNotFound(NiimbotError):
    code = "printer_not_found"


class PrinterOff(NiimbotError):
    code = "printer_off"


class PrinterBusy(NiimbotError):
    code = "printer_busy"


class PrinterFault(NiimbotError):
    """The printer reported a problem, for example an open lid or no paper."""

    code = "printer_fault"


class CommunicationError(NiimbotError):
    code = "communication_error"


class LabelError(NiimbotError):
    """The label definition or its data is invalid."""

    code = "invalid_label"


class TemplateNotFound(LabelError):
    code = "template_not_found"
