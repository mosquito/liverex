"""Stands in for the Bluetooth service, with a keyboard and a phone that were here before."""

# The annotations are D-Bus types, not names.
# ruff: noqa: F821

import asyncio
import sys

from dbus_fast.aio import MessageBus
from dbus_fast.constants import PropertyAccess
from dbus_fast.errors import DBusError
from dbus_fast.service import ServiceInterface, dbus_property, method

HEARS = "0000110b-0000-1000-8000-00805f9b34fb"
PLAYS = "0000110a-0000-1000-8000-00805f9b34fb"
MIDI = "03b80e5a-ede8-4b33-a751-6ce34ec4c700"


class Adapter(ServiceInterface):
    def __init__(self):
        super().__init__("org.bluez.Adapter1")

    @dbus_property(access=PropertyAccess.READ)
    def Powered(self) -> "b":
        return True

    @dbus_property(access=PropertyAccess.READ)
    def UUIDs(self) -> "as":
        return [HEARS]


class Device(ServiceInterface):
    def __init__(self, address, name, service, connected):
        super().__init__("org.bluez.Device1")
        self.values = address, name, service, connected

    @dbus_property(access=PropertyAccess.READ)
    def Address(self) -> "s":
        return self.values[0]

    @dbus_property(access=PropertyAccess.READ)
    def Alias(self) -> "s":
        return self.values[1]

    @dbus_property(access=PropertyAccess.READ)
    def UUIDs(self) -> "as":
        return [self.values[2]]

    @dbus_property(access=PropertyAccess.READ)
    def Connected(self) -> "b":
        return self.values[3]

    @dbus_property(access=PropertyAccess.READ)
    def Paired(self) -> "b":
        return True

    @dbus_property(access=PropertyAccess.READ)
    def Trusted(self) -> "b":
        return True

    @method()
    def Connect(self):
        raise DBusError("org.bluez.Error.Failed", "It is switched off")


class Transport(ServiceInterface):
    """It is there while the sound of a phone comes through."""

    def __init__(self):
        super().__init__("org.bluez.MediaTransport1")

    @dbus_property(access=PropertyAccess.READ)
    def State(self) -> "s":
        return "active"


async def main():
    bus = await MessageBus(bus_address=sys.argv[1]).connect()
    radio = "/org/bluez/hci0"
    phone = f"{radio}/dev_A0_00_00_00_00_01"
    bus.export(radio, Adapter())
    bus.export(f"{radio}/dev_C0_00_00_00_00_02", Device("C0:00:00:00:00:02", "Stage keyboard", MIDI, False))
    bus.export(phone, Device("A0:00:00:00:00:01", "Anna's phone", PLAYS, True))
    bus.export(f"{phone}/fd0", Transport())
    await bus.request_name("org.bluez")
    await bus.wait_for_disconnect()


asyncio.run(main())
