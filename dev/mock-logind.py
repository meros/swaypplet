#!/usr/bin/env python3
"""A logind of one session, for a harness on a system bus of its own.

    mock-logind.py FILE      the session is locked while FILE exists

Needs dbus-python and pygobject."""
import os
import sys

import dbus
import dbus.service
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

FLAG = sys.argv[1]
SESSION = "/org/freedesktop/login1/session/mock"
PROPS = "org.freedesktop.DBus.Properties"


class Manager(dbus.service.Object):
    @dbus.service.method("org.freedesktop.login1.Manager", in_signature="s", out_signature="o")
    def GetSession(self, _id):
        return dbus.ObjectPath(SESSION)


class Session(dbus.service.Object):
    @dbus.service.method(PROPS, in_signature="ss", out_signature="v")
    def Get(self, _iface, name):
        return self.all()[name]

    @dbus.service.method(PROPS, in_signature="s", out_signature="a{sv}")
    def GetAll(self, _iface):
        return self.all()

    @dbus.service.signal(PROPS, signature="sa{sv}as")
    def PropertiesChanged(self, iface, changed, gone):
        pass

    def all(self):
        return {"LockedHint": dbus.Boolean(os.path.exists(FLAG)), "Id": "mock", "Active": True}


DBusGMainLoop(set_as_default=True)
bus = dbus.bus.BusConnection(os.environ["DBUS_SYSTEM_BUS_ADDRESS"])
manager = Manager(bus, "/org/freedesktop/login1")
session = Session(bus, SESSION)
name = dbus.service.BusName("org.freedesktop.login1", bus)
last = [os.path.exists(FLAG)]


def look():
    now = os.path.exists(FLAG)
    if now != last[0]:
        last[0] = now
        session.PropertiesChanged("org.freedesktop.login1.Session", {"LockedHint": now}, [])
    return True


GLib.timeout_add(50, look)
GLib.MainLoop().run()
