"""A saved workspace with one free Modbus client and no simulator: its points and its trend side by side.
It polls the inverter that `--demo points`, run by a second copy of the app, simulates on 127.0.0.1:5020.
Usage: client-workspace.py <vt-engine/templates/modbus.json> <workspace.json>"""
import json
import pathlib
import sys

data = json.load(open(sys.argv[1]))
profiles = data if isinstance(data, list) else next(v for v in data.values() if isinstance(v, list))
profile = next(p for p in profiles if p["id"] == "sma-inverter")


def get(item, snake):
    head, *rest = snake.split("_")
    return item.get(snake, item.get(head + "".join(word.title() for word in rest)))


# As `master_for` in vt-engine/src/templates.rs.
blocks, address = [], get(profile, "base_address")
for register in profile["registers"]:
    counter = bool(get(register, "is_counter"))
    blocks.append({"name": register["name"].replace("_", " "), "area": "holding", "start": address, "count": 1,
                   "data_type": "f64" if counter else "f32", "unit": register.get("unit") or "",
                   "scale": 1.0, "offset": 0.0})
    address += 4 if counter else 2
spec = {"kind": "modbus_master", "link": {"transport": "tcp", "host": "127.0.0.1", "port": 5020}, "unit_id": 1,
        "poll_ms": 1000, "timeout_ms": 2000, "word_order": "big", "blocks": blocks}
workspace = {
    "connections": [{"id": 1, "name": f"{profile['manufacturer']} {profile['model']}", "spec": spec}],
    "panes": [{"id": 2, "connection": 1, "view": "points"}, {"id": 3, "connection": 1, "view": "trend"}],
    "tabs": [{"id": 4, "focused": 2, "layout": {"split": {
        "axis": "horizontal", "ratio": 0.5, "first": {"leaf": 2}, "second": {"leaf": 3}}}}],
    "active_tab": 4,
    "ui": {"inspector_open": False, "appearance": "dark"},
    "next_id": 4,
}
path = pathlib.Path(sys.argv[2])
path.parent.mkdir(parents=True, exist_ok=True)
path.write_text(json.dumps(workspace))
