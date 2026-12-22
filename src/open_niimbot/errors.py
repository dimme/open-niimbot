"""Errors shown to users."""


class NiimbotError(Exception):
    pass


class PrinterNotFound(NiimbotError):
    pass


class BluetoothUnavailable(PrinterNotFound):
    """This computer has no Bluetooth, or it is switched off."""


class PrinterOff(NiimbotError):
    pass


class PrinterBusy(NiimbotError):
    pass


class PrinterFault(NiimbotError):
    """The printer reported a problem, for example an open lid or no paper."""


class CommunicationError(NiimbotError):
    pass


class LabelError(NiimbotError):
    """The label definition or its data is invalid."""


class TemplateNotFound(LabelError):
    pass
