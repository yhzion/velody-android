"""O11, the old side: what weather.py and navigation.py ask of the outside, called as their callers call them (no ``fetch`` of a test)."""

import dataclasses
import importlib
import logging

import navigation
import weather

PORTS = [80, 443]
MODULES = ["weather", "navigation"]
logging.disable(logging.CRITICAL)


def _set(items):
    """``set`` as weather.py uses it, of words in a fixed order: the dry skies of a day are a set of words, which CPython walks in
    another order in every process, so a draw between two of them is any of the two. The first one seen is one of the legal answers."""
    items = list(items)
    return (
        dict.fromkeys(items)
        if all(isinstance(item, str) for item in items)
        else set(items)
    )


def reset():
    importlib.reload(weather)  # the towns it has learned
    importlib.reload(navigation)
    weather.__dict__["set"] = _set


def call(name, args, kwargs):
    module, function = name.split(".")
    if name == "navigation.fetch":
        return usable(navigation.fetch(tuple(args[0]), tuple(args[1]), args[2]))
    return getattr({"weather": weather, "navigation": navigation}[module], function)(
        *args, **kwargs
    )


def usable(route):
    """The route as the Rust types hold it. Python keeps whatever stands where a number or a road name belongs and falls over it
    later, when the way is told or drawn; Rust refuses such an answer at once. Both mean: no way to be had. A whole number of a
    router is the same number on the screen as its float."""
    def number(value):
        if isinstance(value, (int, float)):
            return float(value)
        raise TypeError("not a number")

    line = [[number(lat), number(lon)] for lat, lon in route.line]
    steps = []
    for step in route.steps:
        if not isinstance(step.road, str):
            raise TypeError("a road without a name")
        steps.append({**dataclasses.asdict(step), "lat": number(step.lat), "lon": number(step.lon)})
    return {"line": line, "seconds": number(route.seconds), "steps": steps}


def said(error):
    """The kinds its callers tell apart: ``WeatherError`` (the question goes to the search), ``LookupError`` (no such place), anything
    else (the service failed). Words of a library are not compared, ours are."""
    if type(error).__name__ == "WeatherError":
        text = str(error)
        return {
            "raises": "WeatherError",
            "text": "weather request failed"
            if text.startswith("weather request failed")
            else text,
        }
    if isinstance(error, LookupError):
        return {
            "raises": "LookupError",
            "text": str(error) if type(error) is LookupError else "",
        }
    return {"raises": "failed"}
