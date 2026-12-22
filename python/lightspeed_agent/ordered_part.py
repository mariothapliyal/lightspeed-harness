"""Compares a part that was really ordered with the part a brief asked for.

The part is given as the hub measured it, never as an agent described it. A
brief may leave room, such as "widen the blocked hole", so what it asked for is
a range for each size and hole. The part may sit anywhere in its file and be
turned by quarter turns: a CAD program need not put its origin in the middle.
"""

from __future__ import annotations

import itertools
import math
from dataclasses import dataclass
from typing import Any, Iterator, Mapping, Sequence

TOL_MM = 0.05
# How far the volume may be from the plain box less its holes, for small chamfers and fillets.
VOLUME_SHARE = 0.05
# From the least evidence to the most: more than the brief asks for is not wrong.
EVIDENCE_LEVELS = ("finished_part_only", "inspection_report", "full_traceability")


@dataclass(frozen=True)
class AskedHole:
    """A hole along Z at (x, y) from the middle of the part, and the room the brief leaves. A blind
    one is drilled from +Z."""

    x_mm: float
    y_mm: float
    #: From the smallest to the largest diameter that still does what the brief asks.
    diameter_mm: tuple[float, float]
    #: The depths a blind hole may have, or None when only a through hole will do.
    blind_mm: tuple[float, float] | None = None
    through: bool = True


@dataclass(frozen=True)
class Asked:
    """What a brief asks for: smallest and largest size along each axis, the holes and the materials."""

    size_mm: tuple[tuple[float, float], tuple[float, float], tuple[float, float]]
    holes: tuple[AskedHole, ...]
    materials: tuple[str, ...]


def exactly(*sizes: float) -> tuple[tuple[float, float], ...]:
    return tuple((size, size) for size in sizes)


def _within(value: float, room: tuple[float, float]) -> bool:
    return room[0] - TOL_MM <= value <= room[1] + TOL_MM


def _turns() -> Iterator[tuple[tuple[int, int, int], tuple[int, int, int]]]:
    """The 24 ways to turn a part by quarter turns, as the axis each new axis comes from and its
    sign. Mirror images are left out: a mirrored part is another part."""
    for order in itertools.permutations(range(3)):
        swaps = sum(order[i] > order[j] for i in range(3) for j in range(i + 1, 3))
        for signs in itertools.product((1, -1), repeat=3):
            if math.prod(signs) * (-1) ** swaps == 1:
                yield order, signs


def _hole_fits(hole: Mapping[str, Any], asked: AskedHole) -> bool:
    if math.hypot(hole["at"][0] - asked.x_mm, hole["at"][1] - asked.y_mm) > TOL_MM:
        return False
    if not _within(hole["diameter_mm"], asked.diameter_mm):
        return False
    if hole["through"]:
        return asked.through
    return asked.blind_mm is not None and hole["from_top"] and _within(hole["length_mm"], asked.blind_mm)


def _pairs_off(holes: Sequence[Mapping[str, Any]], asked: Sequence[AskedHole]) -> bool:
    """Whether each hole is one asked for and none is missing. Asked holes are far apart, so the
    first that fits is the only one."""
    left = list(asked)
    for hole in holes:
        match = next((want for want in left if _hole_fits(hole, want)), None)
        if match is None:
            return False
        left.remove(match)
    return not left


def wrong_with_part(measured: Mapping[str, Any], asked: Asked) -> list[str]:
    """What is wrong with the part `lsh inspect-geometry` measured, in words; empty when it is the one asked for.

    `measured` is the `metadata` of the hub's reply."""
    if not measured.get("passed") or not measured.get("measurements"):
        return ["the hub could not measure the part that was ordered"]
    sizes = measured["measurements"]
    low, high = sizes["bbox_min_mm"], sizes["bbox_max_mm"]
    size = [b - a for a, b in zip(low, high)]
    middle = [(a + b) / 2 for a, b in zip(low, high)]
    holes = [feature for feature in measured.get("features") or [] if feature["kind"] == "hole"]
    size_fits = False
    for order, signs in _turns():
        if not all(_within(size[order[axis]], asked.size_mm[axis]) for axis in range(3)):
            continue
        size_fits = True
        turned = []
        for hole in holes:
            if abs(hole["axis_direction"][order[2]]) < 1 - 1e-6:
                break
            at = [signs[axis] * (hole["axis_origin_mm"][order[axis]] - middle[order[axis]]) for axis in range(3)]
            down = signs[2] * hole["axis_direction"][order[2]] * hole["length_mm"]
            top = max(at[2], at[2] + down)
            turned.append({**hole, "at": at, "from_top": abs(top - size[order[2]] / 2) <= TOL_MM})
        if len(turned) == len(holes) and _pairs_off(turned, asked.holes):
            solid = math.prod(size) - sum(math.pi * (h["diameter_mm"] / 2) ** 2 * h["length_mm"] for h in holes)
            if abs(sizes["volume_mm3"] - solid) > VOLUME_SHARE * solid:
                return [f"its volume is {sizes['volume_mm3']:.0f} mm³, where the block with its holes has {solid:.0f}"]
            return []
    shown = " x ".join(f"{side:g}" for side in (round(value, 3) for value in size))
    if not size_fits:
        wanted = " x ".join(f"{a:g}" if a == b else f"{a:g} to {b:g}" for a, b in asked.size_mm)
        return [f"it is {shown} mm, where the brief asks for {wanted}"]
    said = ", ".join(
        f"Ø{round(hole['diameter_mm'], 3):g} {'through' if hole['through'] else str(round(hole['length_mm'], 3)) + ' deep'}"
        for hole in holes
    )
    return [f"its holes ({said or 'none'}) are not the {len(asked.holes)} the brief asks for, by place, diameter and depth"]


def wrong_with_order(
    order: Mapping[str, Any], measured: Mapping[str, Any], asked: Asked, *, quantity: int, service_tier: str,
    evidence_level: str,
) -> list[str]:
    """What is wrong with an order as the hub holds it (its `content`), compared with the brief."""
    wrong = wrong_with_part(measured, asked)
    if order["material"] not in asked.materials:
        wrong.append(f"it is ordered in {order['material']}, where the brief allows {' or '.join(asked.materials)}")
    if order["quantity"] != quantity:
        wrong.append(f"{order['quantity']} were ordered, where the brief asks for {quantity}")
    tier = (order.get("lead_time") or {}).get("service_tier")
    if tier != service_tier:
        wrong.append(f"it is on the {tier} tier, where the brief asks for {service_tier}")
    if EVIDENCE_LEVELS.index(order["evidence_level"]) < EVIDENCE_LEVELS.index(evidence_level):
        wrong.append(f"it asks for {order['evidence_level']} evidence, where the brief asks for {evidence_level}")
    return wrong
