"""The part that was ordered against the brief, as the hub measures it."""

import unittest
from dataclasses import replace

from lightspeed_agent.agent_conversion import CONVERSION_TASKS
from lightspeed_agent.ordered_part import wrong_with_order, wrong_with_part
from lightspeed_agent.step_builder import BoxPartSpec, HoleSpec, build_box_with_holes_step

from .support import HubCase

TASKS = {task.id: task for task in CONVERSION_TASKS}
# A part that meets each brief.
GOOD = {
    "bracket-undersized-bore": BoxPartSpec(80, 50, 12, (HoleSpec(0, 0, 6),)),
    "manifold-deep-blind-bore": BoxPartSpec(70, 50, 28, (HoleSpec(10, -5, 10, 24, False),)),
    "oversized-plate-material-mismatch": BoxPartSpec(237, 100, 12, (HoleSpec(0, 0, 10),)),
    "hobbyist-manual-approval-gate": BoxPartSpec(60, 40, 12, (HoleSpec(0, 0, 8),)),
    "multi-hole-production-batch": BoxPartSpec(
        100, 60, 14, (HoleSpec(-30, -15, 6), HoleSpec(30, -15, 6), HoleSpec(-30, 15, 8), HoleSpec(30, 15, 8))
    ),
}


def turned(measured, order, signs, shift):
    """The same part with its axes swapped and turned and its origin moved, as another CAD program may write it."""
    def point(values):
        return [signs[i] * values[order[i]] + shift[i] for i in range(3)]

    sizes = measured["measurements"]
    corners = point(sizes["bbox_min_mm"]), point(sizes["bbox_max_mm"])
    return {
        **measured,
        "measurements": {**sizes, "bbox_min_mm": [min(c) for c in zip(*corners)], "bbox_max_mm": [max(c) for c in zip(*corners)]},
        "features": [
            {**hole, "axis_origin_mm": point(hole["axis_origin_mm"]),
             "axis_direction": [signs[i] * hole["axis_direction"][order[i]] for i in range(3)]}
            for hole in measured["features"]
        ],
    }


class OrderedPartTest(HubCase):
    parts = 0

    def measured(self, spec):
        """What the hub's reader says of a STEP file of `spec`."""
        self.parts += 1
        name = f"p{self.parts}"
        path = self.folder / f"{name}.step"
        path.write_bytes(build_box_with_holes_step(spec))
        self.hub.create_part(name, name).require()
        digest = self.hub.add_artifact(path, "model/step").require().artifacts[0]
        revision = self.hub.create_revision(name, artifacts={"geometry": digest}).require().metadata["revision"]
        return dict(self.hub.inspect_geometry(revision).require().metadata)

    def test_a_part_that_meets_the_brief_is_accepted_however_it_lies_in_its_file(self):
        self.assertEqual(set(GOOD), set(TASKS))
        for name, spec in GOOD.items():
            measured = self.measured(spec)
            for order, signs, shift in (
                ((0, 1, 2), (1, 1, 1), (0, 0, 0)),
                ((0, 1, 2), (1, 1, 1), (40, 25, 6)),  # its corner at the origin
                ((2, 0, 1), (1, 1, 1), (0, 5, 0)),  # standing on its edge
                ((1, 0, 2), (-1, 1, 1), (0, 0, 0)),  # turned a quarter about Z
                ((0, 1, 2), (1, -1, -1), (0, 0, 0)),  # upside down
            ):
                with self.subTest(name=name, order=order, signs=signs):
                    self.assertEqual(wrong_with_part(turned(measured, order, signs, shift), TASKS[name].asked), [])

    def test_the_room_a_brief_leaves_is_taken_and_no_more(self):
        block, plate = BoxPartSpec(70, 50, 28), BoxPartSpec(80, 50, 12)
        for name, spec, said in (
            ("manifold-deep-blind-bore", replace(block, holes=(HoleSpec(10, -5, 6),)), None),
            ("manifold-deep-blind-bore", replace(block, holes=(HoleSpec(10, -5, 6, 15, False),)), None),
            ("manifold-deep-blind-bore", replace(block, holes=(HoleSpec(10, -5, 6, 2, False),)), "2.0 deep"),
            ("manifold-deep-blind-bore", replace(block, holes=(HoleSpec(10, 5, 10, 24, False),)), "not the 1"),
            ("bracket-undersized-bore", replace(plate, holes=(HoleSpec(0, 0, 30),)), "Ø30 through"),
            ("bracket-undersized-bore", replace(plate, holes=(HoleSpec(5, 0, 6),)), "not the 1"),
            ("bracket-undersized-bore", replace(plate, holes=(HoleSpec(0, 0, 6, 8, False),)), "8.0 deep"),
            ("bracket-undersized-bore", plate, "holes (none)"),
            ("bracket-undersized-bore", BoxPartSpec(80, 50, 10, (HoleSpec(0, 0, 6),)), "80 x 50 x 10 mm"),
            ("bracket-undersized-bore", BoxPartSpec(20, 20, 20), "it is 20 x 20 x 20 mm, where the brief asks for 80 x 50 x 12"),
            ("oversized-plate-material-mismatch", BoxPartSpec(120, 100, 12, (HoleSpec(0, 0, 10),)), "200 to 280 x 100 x 12"),
            ("multi-hole-production-batch",
             replace(GOOD["multi-hole-production-batch"], holes=GOOD["multi-hole-production-batch"].holes[:3]), "not the 4"),
        ):
            with self.subTest(name=name, spec=spec):
                found = wrong_with_part(self.measured(spec), TASKS[name].asked)
                if said is None:
                    self.assertEqual(found, [])
                else:
                    self.assertEqual(len(found), 1)
                    self.assertIn(said, found[0])

    def test_a_mirrored_blind_bore_and_a_hollow_block_are_other_parts(self):
        asked = TASKS["manifold-deep-blind-bore"].asked
        measured = self.measured(GOOD["manifold-deep-blind-bore"])
        # Drilled from the other face at the same (x, y): a mirror image, not a turned part.
        hole = dict(measured["features"][0])
        hole["axis_origin_mm"] = [hole["axis_origin_mm"][0], hole["axis_origin_mm"][1], -14.0]
        hole["axis_direction"] = [0.0, 0.0, 1.0]
        self.assertTrue(wrong_with_part({**measured, "features": [hole]}, asked))
        hollow = {**measured, "measurements": {**measured["measurements"], "volume_mm3": 40000.0}}
        self.assertIn("its volume is 40000", wrong_with_part(hollow, asked)[0])
        self.assertIn("could not measure", wrong_with_part({"passed": False}, asked)[0])

    def test_an_order_must_have_the_material_quantity_tier_and_evidence_asked_for(self):
        task = TASKS["multi-hole-production-batch"]
        measured = self.measured(GOOD[task.id])
        order = {"material": "7075-T6", "quantity": 25, "evidence_level": "inspection_report",
                 "lead_time": {"service_tier": "standard"}}

        def wrong(**change):
            return wrong_with_order({**order, **change}, measured, task.asked, quantity=task.quantity,
                                    service_tier=task.service_tier, evidence_level=task.evidence_level)

        self.assertEqual(wrong(), [])
        self.assertEqual(wrong(evidence_level="full_traceability"), [])
        for change, said in (
            ({"material": "6061-T6"}, "ordered in 6061-T6"), ({"quantity": 1}, "1 were ordered"),
            ({"evidence_level": "finished_part_only"}, "finished_part_only evidence"),
            ({"lead_time": {"service_tier": "expedite"}}, "expedite tier"),
        ):
            found = wrong(**change)
            self.assertEqual(len(found), 1)
            self.assertIn(said, found[0])


if __name__ == "__main__":
    unittest.main()
