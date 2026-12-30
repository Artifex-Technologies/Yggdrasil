#!/usr/bin/env python3
"""An application's accessibility tree as a screen reader finds it: from the AT-SPI registry's desktop down, each node's role,
name, description and actions, read with plain D-Bus calls (python-dbus) on the accessibility bus that AT_SPI_BUS_ADDRESS names.

  walk_atspi.py APP               the tree of the application called APP, one node a line, indented by depth:
                                  role "name" - description actions=click
  walk_atspi.py APP --states      the same with what a screen reader says of a control's state after its description, and
                                  a slider's value and range:
                                  role "name" - description [checked,pressed,selected,disabled] value=N range=MIN..MAX actions=click
  walk_atspi.py APP --press NAME [PART]
                                  do the first action of APP's first node called NAME (of those under the node called PART, when
                                  one is given), as a screen reader's "click" does
  walk_atspi.py APP --focused     the nodes of APP that have the focus (AT-SPI's "focused" state), one a line: role "name"

Exit status: 0 done, 1 no application (or no node with an action, or no part) of that name."""
import os
import sys
import time

import dbus

ACCESSIBLE = "org.a11y.atspi.Accessible"
ACTION = "org.a11y.atspi.Action"
VALUE = "org.a11y.atspi.Value"
DESKTOP = ("org.a11y.atspi.Registry", "/org/a11y/atspi/accessible/root")
# libatspi's names for the roles of the panel's, the lock's and the egui apps' nodes; over D-Bus a role is only its number
ROLES = {
    2: "alert",
    7: "check box",
    11: "combo box",
    16: "dialog",
    23: "frame",
    27: "image",
    29: "label",
    31: "list",
    32: "list item",
    33: "menu",
    35: "menu item",
    37: "page tab",
    39: "panel",
    40: "password text",
    42: "progress bar",
    43: "button",
    44: "radio button",
    48: "scroll bar",
    51: "slider",
    52: "spin button",
    62: "toggle button",
    63: "tool bar",
    67: "unknown",
    75: "application",
    79: "entry",
    83: "heading",
    98: "list box",
    111: "log",
}

bus = dbus.bus.BusConnection(os.environ["AT_SPI_BUS_ADDRESS"])
# AtspiStateType's "focused": its bit in the first word of GetState's two
FOCUSED = 12
# the states --states shows, by their bits in that word (AtspiStateType): a check box's or radio button's "checked", a toggle
# button's (or switch's) "pressed", a list item's "selected"; "disabled" is a control (a node with an action) without "sensitive"
STATES = (("checked", 4), ("pressed", 20), ("selected", 23))
SENSITIVE = 24


def call(ref, interface, method, *args):
    return bus.get_object(ref[0], ref[1], introspect=False).get_dbus_method(method, interface)(*args)


def prop(ref, interface, name):
    return call(ref, "org.freedesktop.DBus.Properties", "Get", interface, name)


def children(ref):
    return [(str(name), str(path)) for name, path in call(ref, ACCESSIBLE, "GetChildren")]


def actions(ref):
    try:
        count = int(prop(ref, ACTION, "NActions"))
    except dbus.DBusException:
        return []  # a node without the Action interface
    return [str(call(ref, ACTION, "GetName", i)) for i in range(count)]


def nodes(ref, depth=0):
    """(depth, ref, role, name, description, actions) of a node and of everything under it, in reading order."""
    role = int(call(ref, ACCESSIBLE, "GetRole"))
    name, description = str(prop(ref, ACCESSIBLE, "Name")), str(prop(ref, ACCESSIBLE, "Description"))
    yield depth, ref, ROLES.get(role, "role %d" % role), name, description, actions(ref)
    for child in children(ref):
        yield from nodes(child, depth + 1)


def focused(ref):
    return bool(int(call(ref, ACCESSIBLE, "GetState")[0]) & (1 << FOCUSED))


def states(ref, acts):
    word = int(call(ref, ACCESSIBLE, "GetState")[0])
    shown = [name for name, bit in STATES if word & (1 << bit)]
    if acts and not word & (1 << SENSITIVE):
        shown.append("disabled")
    return " [%s]" % ",".join(shown) if shown else ""


def number(x):
    x = float(x)
    return "%d" % x if x == int(x) else "%g" % x


def value(ref):
    """A slider's (any node with the Value interface's) " value=N range=MIN..MAX", else nothing."""
    try:
        now, low, high = (prop(ref, VALUE, n) for n in ("CurrentValue", "MinimumValue", "MaximumValue"))
    except dbus.DBusException:
        return ""  # a node without the Value interface
    return " value=%s range=%s..%s" % (number(now), number(low), number(high))


def name_of(ref):
    try:
        return str(prop(ref, ACCESSIBLE, "Name"))
    except dbus.DBusException:
        return None  # an application that went away


def to_press(app, wanted, parent=None):
    """The first node of that name with an action (under one of the parent's name), or None. A node can go away while the tree is
    read, a card that closes takes its nodes with it: the tree is read again then, for 5 s at most."""
    for tries in range(50, 0, -1):
        try:
            parts = [app] if parent is None else [ref for _, ref, _, name, _, _ in nodes(app) if name == parent]
            found = (ref for part in parts for _, ref, _, name, _, acts in nodes(part) if name == wanted and acts)
            return next(found, None)
        except dbus.DBusException:
            if tries == 1:
                raise
            time.sleep(0.1)


def main():
    if not (
        len(sys.argv) == 2
        or (len(sys.argv) == 3 and sys.argv[2] in ("--focused", "--states"))
        or (len(sys.argv) in (4, 5) and sys.argv[2] == "--press")
    ):
        sys.exit(__doc__)
    apps = children(DESKTOP)
    app = next((ref for ref in apps if name_of(ref) == sys.argv[1]), None)
    if app is None:
        known = ", ".join(repr(name_of(ref)) for ref in apps) or "none"
        print("walk_atspi: the registry knows no application called %r (it knows: %s)" % (sys.argv[1], known), file=sys.stderr)
        sys.exit(1)
    if len(sys.argv) >= 4:
        ref = to_press(app, sys.argv[3], *sys.argv[4:])
        if ref is not None:
            call(ref, ACTION, "DoAction", 0)
            return
        print("walk_atspi: %s has no node called %s with an action" % (sys.argv[1], " in ".join(map(repr, sys.argv[3:]))), file=sys.stderr)
        sys.exit(1)
    if len(sys.argv) == 3 and sys.argv[2] == "--focused":
        for _, ref, role, name, _, _ in nodes(app):
            if focused(ref):
                print('%s "%s"' % (role, name))
        return
    with_states = len(sys.argv) == 3
    for depth, ref, role, name, description, acts in nodes(app):
        description = " - " + description if description else ""
        state = states(ref, acts) + value(ref) if with_states else ""
        print('%s%s "%s"%s%s%s' % ("  " * depth, role, name, description, state, " actions=" + ",".join(acts) if acts else ""))


main()
