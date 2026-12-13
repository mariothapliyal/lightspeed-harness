import hashlib
import json
import os
import stat
import tempfile
import unittest
from pathlib import Path

from lightspeed_agent import specify_pmi
from lightspeed_agent.specify_pmi import SpecifyPmiError, TimedOut, cross_check, report

from .support import lsh_path

ENGINE = os.environ.get("LSH_SPECIFY_PMI_TEST_BIN")
FIXTURES = Path(__file__).resolve().parents[2] / "crates" / "harness-geometry" / "tests" / "fixtures"
PLATE = FIXTURES / "plate_with_hole.step"


def fake(folder: Path, body: str) -> tuple[Path, str]:
    script = folder / "specify-pmi"
    script.write_text("#!/bin/sh\n" + body + "\n")
    script.chmod(script.stat().st_mode | stat.S_IEXEC)
    return script, specify_pmi.file_digest(script)


def analysis(source: str, **extra) -> dict:
    return {"schema": 1, "binding": {"source_sha256": source}, "features": [], "existing": [],
            "part": {}, "table": {"rows": []}, **extra}


def reader_hole(**change) -> dict:
    return {"kind": "hole", "id": "hole-1", "diameter_mm": 20.0, "through": True, "length_mm": 10.0,
            "axis_origin_mm": [0.0, 0.0, -5.0], "axis_direction": [0.0, 0.0, 1.0], **change}


def pmi_hole(**change) -> dict:
    return {"id": "holes:6", "diameter_mm": 20.0, "depth_mm": 10.0, "through": True,
            "axis_point_mm": [0.0, 0.0, 5.0], "axis_direction": [0.0, 0.0, -1.0], **change}


class Contract(unittest.TestCase):
    def test_an_unpinned_binary_never_runs(self):
        with tempfile.TemporaryDirectory() as folder:
            marker = Path(folder) / "ran"
            script, _ = fake(Path(folder), f"touch {marker}")
            with self.assertRaisesRegex(SpecifyPmiError, "official"):
                specify_pmi.analyse(script, PLATE)
            self.assertFalse(marker.exists())

    def test_an_analysis_of_another_file_is_refused(self):
        with tempfile.TemporaryDirectory() as folder:
            body = json.dumps(analysis("0" * 64))
            script, digest = fake(Path(folder), f"cat > \"$4\" <<'J'\n{body}\nJ")
            with self.assertRaisesRegex(SpecifyPmiError, "another file"):
                specify_pmi.analyse(script, PLATE, sha256=digest)

    def test_a_slow_run_times_out(self):
        with tempfile.TemporaryDirectory() as folder:
            script, digest = fake(Path(folder), "sleep 5")
            with self.assertRaises(TimedOut):
                specify_pmi.analyse(script, PLATE, sha256=digest, timeout_s=0.2)

    def test_the_worker_sees_only_path_and_its_own_home(self):
        with tempfile.TemporaryDirectory() as folder:
            source = hashlib.sha256(PLATE.read_bytes()).hexdigest()
            body = json.dumps(analysis(source))
            out = Path(folder) / "env.txt"
            script, digest = fake(Path(folder), f"env > {out}\ncat > \"$4\" <<'J'\n{body}\nJ")
            os.environ["LSH_SECRET_FOR_TEST"] = "x"
            try:
                specify_pmi.analyse(script, PLATE, sha256=digest)
            finally:
                del os.environ["LSH_SECRET_FOR_TEST"]
            names = {line.split("=", 1)[0] for line in out.read_text().splitlines()}
            self.assertNotIn("LSH_SECRET_FOR_TEST", names)
            self.assertLessEqual(names, {"PATH", "HOME", "PWD", "SHLVL", "_", "OLDPWD"})

    def test_stated_pmi_is_a_draft_and_suggestions_stay_suggestions(self):
        result = report(analysis("s", part={"material": "Aluminium 6061-T6", "surface_finish": "Ra 1.6 um",
                                            "general_tolerance": "ISO 2768-m"},
                                 table={"rows": [{"id": "part.coating", "state": "gap", "open": True,
                                                  "suggestion": "none"}]}), "s")
        self.assertEqual(result["evidence"], "advisory")
        kinds = {draft["requirement"]["kind"]: draft for draft in result["requirements"]}
        self.assertEqual(kinds["material"]["requirement"]["spec"], "Aluminium 6061-T6")
        self.assertEqual(kinds["surface_finish"]["requirement"]["ra_max"], {"value": 1.6, "unit": "um"})
        self.assertTrue(all(d["source"] == "file" and not d["confirmed"] for d in result["requirements"]))
        self.assertEqual(result["questions"], [{"id": "part.coating", "suggestion": "none",
                                                "suggestion_is": "tool_suggestion"}])

        # Microinch surface finish converts to exact Length in inches without guessing um.
        uin = report(analysis("s", part={"surface_finish": "Ra 63 uin"}), "s")
        self.assertEqual(uin["requirements"][0]["requirement"]["kind"], "surface_finish")
        self.assertEqual(uin["requirements"][0]["requirement"]["ra_max"]["unit"], "in")
        self.assertAlmostEqual(uin["requirements"][0]["requirement"]["ra_max"]["value"], 63e-6, places=12)
        self.assertEqual(uin["questions"], [])

        # Unitless Ra must never guess um; it becomes a note plus an open unit question.
        unitless = report(analysis("s", part={"surface_finish": "Ra 63"}), "s")
        self.assertEqual(unitless["requirements"][0]["requirement"],
                         {"kind": "note", "text": "surface finish: Ra 63"})
        self.assertIn("part.surface_finish_unit", {q["id"] for q in unitless["questions"]})

    def test_each_part_note_is_kept(self):
        result = report(analysis("s", part={"notes": ["Break all edges", "Deburr"]}), "s")
        self.assertEqual([d["requirement"] for d in result["requirements"]],
                         [{"kind": "note", "text": "notes: Break all edges"}, {"kind": "note", "text": "notes: Deburr"}])

    def test_a_hub_refusal_is_reported_as_json(self):
        from contextlib import redirect_stdout
        from io import StringIO
        from unittest import mock

        from lightspeed_agent.hub import HubError

        with mock.patch.object(specify_pmi, "analyse", return_value={"holes": []}), \
                mock.patch.object(specify_pmi, "reader_features", side_effect=HubError("not a solid")), \
                redirect_stdout(StringIO()) as out:
            code = specify_pmi.main(["analyse", str(PLATE), "--binary", "x", "--root", "r",
                                     "--tenant", "t", "--actor", "a"])
        self.assertEqual((code, json.loads(out.getvalue())), (2, {"status": "refused", "reason": "not a solid"}))

    def test_a_hub_command_refused_by_the_reader_is_reported_as_json(self):
        from contextlib import redirect_stdout
        from io import StringIO
        from unittest import mock

        from lightspeed_agent.hub import Refused, ToolResult

        refused = Refused(ToolResult(ok=False, summary="geometry is not a closed solid"))
        with mock.patch.object(specify_pmi, "analyse", return_value={"holes": []}), \
                mock.patch.object(specify_pmi, "reader_features", side_effect=refused), \
                redirect_stdout(StringIO()) as out:
            code = specify_pmi.main(["analyse", str(PLATE), "--binary", "x", "--root", "r",
                                     "--tenant", "t", "--actor", "a"])
        self.assertEqual((code, json.loads(out.getvalue())),
                         (2, {"status": "refused", "reason": "geometry is not a closed solid"}))

    def test_a_missing_binary_is_reported_as_json(self):
        from contextlib import redirect_stdout
        from io import StringIO

        with tempfile.TemporaryDirectory() as folder, redirect_stdout(StringIO()) as out:
            missing = Path(folder) / "specify-pmi"
            code = specify_pmi.main(["analyse", str(PLATE), "--binary", str(missing)])
        self.assertEqual((code, json.loads(out.getvalue())),
                         (2, {"status": "refused", "reason": f"no specify-pmi at {missing}"}))

    def test_a_non_finite_or_invalid_hole_is_refused(self):
        feature = {"id": "holes:1", "family": "holes", "record": {"diameter": float("nan"), "depth": 1,
                   "location": [0, 0, 0], "axis": [0, 0, 1]}}
        with self.assertRaisesRegex(SpecifyPmiError, "finite"):
            report(analysis("s", features=[feature]), "s")
        for bad_record in (
            {"diameter": -5, "depth": 1, "location": [0, 0, 0], "axis": [0, 0, 1]},
            {"diameter": 5, "depth": 0, "location": [0, 0, 0], "axis": [0, 0, 1]},
            {"diameter": 5, "depth": 1, "location": [0, 0, 0], "axis": [0, 0, 0]},
        ):
            with self.assertRaises(SpecifyPmiError):
                report(analysis("s", features=[{"id": "holes:1", "family": "holes", "record": bad_record}]), "s")

    def test_reader_features_refuses_when_inspection_did_not_pass(self):
        from unittest import mock
        from lightspeed_agent.hub import Hub, ToolResult

        with tempfile.TemporaryDirectory() as folder:
            hub = Hub(Path(folder) / "data", "shop", "tester", lsh=lsh_path())
            failed = ToolResult(
                ok=True,
                summary="Inspection failed",
                findings=("open shell",),
                metadata={"passed": False, "features": []},
            )
            with mock.patch.object(Hub, "inspect_geometry", return_value=failed):
                with self.assertRaisesRegex(SpecifyPmiError, "failed geometry inspection"):
                    specify_pmi.reader_features(hub, "plate", PLATE)


class Quote(unittest.TestCase):
    STEP = (b"#1=DESCRIPTIVE_REPRESENTATION_ITEM('material','Aluminium 6061-T6');\n"
            b"#2=DESCRIPTIVE_REPRESENTATION_ITEM('tolerance class','ISO 2768-m');\n"
            b"#3=(LENGTH_MEASURE_WITH_UNIT()MEASURE_REPRESENTATION_ITEM()"
            b"MEASURE_WITH_UNIT(LENGTH_MEASURE(1.6),#9)REPRESENTATION_ITEM('characteristic value'));\n"
            b"#5=REPRESENTATION('',(#1,#2,#3,#4),#9);\n"
            b"#900=PRODUCT_DEFINITION('design','',#901,#902);\n"
            b"#903=PROPERTY_DEFINITION('material property','material name',#900);\n"
            b"#904=PROPERTY_DEFINITION_REPRESENTATION(#903,#5);\n")
    # The part's material property, stating #1, #2 and #4.
    USES = (b"#5=REPRESENTATION('',(#1,#2,#4),#9);\n"
            b"#900=PRODUCT_DEFINITION('design','',#901,#902);\n"
            b"#903=PROPERTY_DEFINITION('material property','material name',#900);\n"
            b"#904=PROPERTY_DEFINITION_REPRESENTATION(#903,#5);\n")

    def test_the_one_line_stating_a_value_is_quoted_exactly(self):
        start, end, excerpt = specify_pmi.quote(self.STEP, "material", "Aluminium 6061-T6")
        self.assertEqual(self.STEP[start:end].decode(), excerpt)
        self.assertTrue(excerpt.startswith("#1="))

    def test_a_roughness_is_found_by_its_number(self):
        start, _, excerpt = specify_pmi.quote(self.STEP, "surface_finish", "Ra 1.6")
        self.assertTrue(excerpt.startswith("#3="), excerpt)
        self.assertIsNone(specify_pmi.quote(self.STEP, "surface_finish", "Ra 3.2"))

    def test_a_value_on_no_line_or_two_lines_is_not_quoted(self):
        self.assertIsNone(specify_pmi.quote(self.STEP, "material", "Steel"))
        twice = self.STEP + b"#4=DESCRIPTIVE_REPRESENTATION_ITEM('x','ISO 2768-m');\n"
        self.assertIsNone(specify_pmi.quote(twice, "general_tolerance", "ISO 2768-m"))

    def test_a_statement_in_a_comment_is_never_quoted(self):
        data = (b"#1=DESCRIPTIVE_REPRESENTATION_ITEM('material', 'Aluminium 6061-T6');\n"
                b"/* #99001=DESCRIPTIVE_REPRESENTATION_ITEM('decoy','Aluminium 6061-T6'); */\n" + self.USES)
        start, end, excerpt = specify_pmi.quote(data, "material", "Aluminium 6061-T6")
        self.assertEqual((start, excerpt), (0, "#1=DESCRIPTIVE_REPRESENTATION_ITEM('material', 'Aluminium 6061-T6');"))

    def test_a_comment_inside_another_statement_is_never_quoted(self):
        data = (b"#1=DESCRIPTIVE_REPRESENTATION_ITEM('material', 'Aluminium 6061-T6');\n"
                b"#2=PLANE('top' /* DESCRIPTIVE_REPRESENTATION_ITEM('decoy','Aluminium 6061-T6') */ ,#6);\n"
                + self.USES)
        start, end, excerpt = specify_pmi.quote(data, "material", "Aluminium 6061-T6")
        self.assertEqual((start, excerpt), (0, "#1=DESCRIPTIVE_REPRESENTATION_ITEM('material', 'Aluminium 6061-T6');"))
        decoy_only = data.split(b"\n", 1)[1]
        self.assertIsNone(specify_pmi.quote(decoy_only, "material", "Aluminium 6061-T6"))

    def test_a_semicolon_in_a_string_does_not_end_the_statement(self):
        data = (b"#0=PLANE('a;b',#6);\n#1=DESCRIPTIVE_REPRESENTATION_ITEM('material','Aluminium; 6061-T6');\n"
                + self.USES)
        _, _, excerpt = specify_pmi.quote(data, "material", "Aluminium; 6061-T6")
        self.assertEqual(excerpt, "#1=DESCRIPTIVE_REPRESENTATION_ITEM('material','Aluminium; 6061-T6');")

    def test_only_an_entity_something_uses_is_quoted(self):
        real = b"#1=DESCRIPTIVE_REPRESENTATION_ITEM( 'Aluminium 6061-T6' , 'Aluminium 6061-T6' );\n"
        decoy = b"#99001=DESCRIPTIVE_REPRESENTATION_ITEM('decoy','Aluminium 6061-T6');\n"
        mention = b"#7=PLANE('#99001',#6);\n/* #99001 */\n"
        start, _, excerpt = specify_pmi.quote(real + self.USES + mention + decoy, "material", "Aluminium 6061-T6")
        self.assertEqual((start, excerpt), (0, real.decode().strip()))
        self.assertIsNone(specify_pmi.quote(real + mention + decoy, "material", "Aluminium 6061-T6"))

    def test_a_material_is_quoted_only_from_the_parts_material_property(self):
        decoy = (b"#99001=DESCRIPTIVE_REPRESENTATION_ITEM('decoy','Aluminium 6061-T6');\n"
                 b"#99002=REPRESENTATION('supplier notes',(#99001),#9);\n")
        for real in (b"#1=DESCRIPTIVE_REPRESENTATION_ITEM( 'Aluminium 6061-T6','Aluminium 6061-T6');\n",
                     b"#1=DESCRIPTIVE_REPRESENTATION_ITEM ('Aluminium 6061-T6','Aluminium 6061-T6');\n"):
            with self.subTest(real=real):
                start, _, excerpt = specify_pmi.quote(real + self.USES + decoy, "material", "Aluminium 6061-T6")
                self.assertEqual((start, excerpt), (0, real.decode().strip()))
                unlinked = real + b"#5=REPRESENTATION('',(#1),#9);\n" + decoy
                self.assertIsNone(specify_pmi.quote(unlinked, "material", "Aluminium 6061-T6"))
        other = self.USES.replace(b"'material property'", b"'supplier property'")
        real = b"#1=DESCRIPTIVE_REPRESENTATION_ITEM('Aluminium 6061-T6','Aluminium 6061-T6');\n"
        self.assertIsNone(specify_pmi.quote(real + other, "material", "Aluminium 6061-T6"))

    def test_a_material_on_the_parts_shape_or_as_a_material_property_is_quoted(self):
        real = b"#1=DESCRIPTIVE_REPRESENTATION_ITEM('Aluminium 6061-T6','Aluminium 6061-T6');\n"
        chains = {
            "shape": self.USES.replace(b"'material name',#900", b"'material name',#905")
            + b"#905=PRODUCT_DEFINITION_SHAPE('','',#900);\n",
            "subtypes": self.USES.replace(b"#903=PROPERTY_DEFINITION('material property'", b"#903=MATERIAL_PROPERTY('material'")
            .replace(b"#904=PROPERTY_DEFINITION_REPRESENTATION(#903,#5)", b"#904=MATERIAL_PROPERTY_REPRESENTATION(#903,#5,#906)"),
        }
        for name, chain in chains.items():
            with self.subTest(name):
                _, _, excerpt = specify_pmi.quote(real + chain, "material", "Aluminium 6061-T6")
                self.assertEqual(excerpt, real.decode().strip())

    def test_a_datum_is_quoted_by_its_callout(self):
        entry = {"kind": "datum", "type": "A", "faces": [2], "text": "datum A"}
        self.assertEqual(specify_pmi.callout_name(entry), "Datum A")
        data = b"#488=DRAUGHTING_CALLOUT('Datum A',(#487));\n"
        self.assertEqual(specify_pmi.quote_callout(data, "Datum A"), (0, 42, data[:42].decode()))
        self.assertIsNone(specify_pmi.callout_name({"kind": "geometric_tolerance", "text": "flatness"}))

    def test_a_requirement_tied_to_a_feature_when_confirmed_is_not_part_wide(self):
        content = {"part": "p", "feature": None, "requirement": {"kind": "surface_finish"}}
        self.assertTrue(specify_pmi.part_wide({"content": content, "feature": None}))
        self.assertFalse(specify_pmi.part_wide({"content": content, "feature": "hole-1"}))
        self.assertFalse(specify_pmi.part_wide({"content": {**content, "feature": "hole-1"}, "feature": None}))

    def test_a_merged_pattern_question_names_the_holes_its_faces_cover(self):
        holes = [{"id": f"holes:{n}", "family": "holes",
                  "record": {"diameter": 5.0, "depth": 12.0, "bottom": "through",
                             "location": [x, 0.0, 12.0], "axis": [0.0, 0.0, -1.0]}}
                 for n, x in ((7, -25.0), (14, 25.0), (21, 50.0), (28, 75.0))]
        patterns = [{"id": "hole_patterns.set:7.14", "family": "hole_patterns", "members": ["holes:7", "holes:14"]},
                    {"id": "hole_patterns.set:21.28", "family": "hole_patterns", "members": ["holes:21", "holes:28"]}]
        result = report(analysis("s", features=[*holes, *patterns]), "s")
        # Hole 14 is a datum, asked about on its own; the equal pattern 21/28 shares the answer.
        said = specify_pmi.describe_feature("hole_patterns.set:7.14", result, [7, 21, 28])
        self.assertEqual(said, "the pattern of the Ø5 hole 12 deep through at (-25, 0, 12), "
                               "the Ø5 hole 12 deep through at (50, 0, 12), "
                               "the Ø5 hole 12 deep through at (75, 0, 12)")

    def test_a_blind_pattern_question_names_its_holes_so_a_resize_asks_again(self):
        def part(diameter: float) -> dict:
            members = [{"id": f"holes:{n}.{n + 1}", "family": "holes",
                        "record": {"diameter": diameter, "depth": 6.0, "bottom": "flat",
                                   "location": [x, 0.0, 12.0], "axis": [0.0, 0.0, -1.0]}}
                       for n, x in ((7, -25.0), (14, 25.0))]
            pattern = {"id": "hole_patterns.set:7.8.14.15", "family": "hole_patterns",
                       "members": ["holes:7.8", "holes:14.15"]}
            return report(analysis("s", features=[*members, pattern]), "s")

        # Specify PMI's question lists the bore faces only, not the floors.
        first = specify_pmi.describe_feature("hole_patterns.set:7.8.14.15", part(8.0), [7, 14])
        self.assertEqual(first, "the pattern of the Ø8 hole 6 deep at (-25, 0, 12), the Ø8 hole 6 deep at (25, 0, 12)")
        self.assertNotEqual(specify_pmi.describe_feature("hole_patterns.set:7.8.14.15", part(10.0), [7, 14]), first)

    def test_a_callout_is_quoted_by_its_name_as_step_writes_it(self):
        data = b"#7=PLANE('a',#6);\n#8=DRAUGHTING_CALLOUT('\\X2\\2300\\X0\\20 H7',(#5));\n"
        self.assertEqual(specify_pmi.quote_callout(data, "\u230020 H7"),
                         (18, 66, "#8=DRAUGHTING_CALLOUT('\\X2\\2300\\X0\\20 H7',(#5));"))
        self.assertIsNone(specify_pmi.quote_callout(data, "\u230020 H8"))

    def test_a_pattern_question_names_each_hole_so_a_resize_asks_again(self):
        def part(diameter: float) -> dict:
            members = [{"id": f"holes:{n}", "family": "holes",
                        "record": {"diameter": diameter, "depth": 12.0, "bottom": "through",
                                   "location": [x, 0.0, 12.0], "axis": [0.0, 0.0, -1.0]}}
                       for n, x in ((7, -25.0), (14, 25.0))]
            pattern = {"id": "hole_patterns.set:7.14", "family": "hole_patterns", "members": ["holes:7", "holes:14"]}
            return report(analysis("s", features=[*members, pattern]), "s")

        first = specify_pmi.describe_feature("hole_patterns.set:7.14", part(5.0))
        self.assertEqual(first, "the pattern of the Ø5 hole 12 deep through at (-25, 0, 12), "
                                "the Ø5 hole 12 deep through at (25, 0, 12)")
        self.assertNotEqual(specify_pmi.describe_feature("hole_patterns.set:7.14", part(6.0)), first)
        self.assertIsNone(specify_pmi.describe_feature("planes:0-5", part(5.0)))

    def test_a_unitless_finish_is_the_part_finish_and_its_unit_question_names_it(self):
        self.assertEqual(specify_pmi.slot({"kind": "note", "text": "surface finish: Ra 1.6"}), "surface_finish")
        self.assertIsNone(specify_pmi.slot({"kind": "note", "text": "surface finish: no polishing"}))
        self.assertIsNone(specify_pmi.slot({"kind": "note", "text": "surface finish: follow shop procedure ABC-42"}))
        self.assertEqual(specify_pmi.slot({"kind": "note", "text": "surface finish: Ra0.8"}), "surface_finish")
        question = {"id": "part.surface_finish_unit", "suggestion": None}

        def result(value):
            return {"requirements": [{"stated": {"key": "surface_finish", "value": value}}]}

        first = specify_pmi.question_about(question, result("Ra 1.6"))
        self.assertEqual(first, "the surface finish 'Ra 1.6'")
        self.assertNotEqual(specify_pmi.question_about(question, result("Ra 3.2")), first)


class CrossCheck(unittest.TestCase):
    def test_the_same_hole_seen_from_either_end_agrees(self):
        self.assertTrue(cross_check([pmi_hole()], [reader_hole()])["passed"])

    def test_a_different_diameter_or_an_offset_axis_is_a_finding(self):
        for reader in (reader_hole(diameter_mm=20.5), reader_hole(axis_origin_mm=[0.5, 0.0, -5.0]),
                       reader_hole(through=False), reader_hole(axis_direction=[1.0, 0.0, 0.0])):
            result = cross_check([pmi_hole()], [reader])
            self.assertFalse(result["passed"])
            self.assertEqual((result["only_specify_pmi"], result["only_reader"]), (["holes:6"], ["hole-1"]))

    def test_coaxial_blind_holes_pair_by_where_they_start_and_end(self):
        upper = pmi_hole(id="holes:upper", through=False, depth_mm=8.0, axis_point_mm=[0.0, 0.0, 20.0])
        lower = pmi_hole(id="holes:lower", through=False, axis_point_mm=[0.0, 0.0, 0.0], axis_direction=[0.0, 0.0, 1.0])
        reader = [reader_hole(id="hole-lower", through=False, axis_origin_mm=[0.0, 0.0, 0.0]),
                  reader_hole(id="hole-upper", through=False, length_mm=8.0, axis_origin_mm=[0.0, 0.0, 12.0])]
        self.assertEqual(cross_check([upper, lower], reader)["agreed"],
                         [{"specify_pmi": "holes:upper", "reader": "hole-upper"},
                          {"specify_pmi": "holes:lower", "reader": "hole-lower"}])
        self.assertFalse(cross_check([upper], [reader_hole(id="hole-lower", through=False, length_mm=8.0,
                                                           axis_origin_mm=[0.0, 0.0, 0.0])])["passed"])

    def test_a_counterbored_holes_bore_starts_below_its_counterbore(self):
        # As specify-pmi 0.4.0 and the reader see the Ø22 bore under a Ø32 x 4 counterbore in a 12 mm plate.
        record = {"diameter": 22.0, "depth": 8.0, "bottom": "through", "location": [0.0, 0.0, 12.0],
                  "axis": [0.0, 0.0, -1.0], "cbore": {"diameter": 32.0, "depth": 4.0, "faces": [13]},
                  "spotface": None, "csink": None}
        bored = specify_pmi.hole({"id": "holes:13.25", "record": record})
        reader = [reader_hole(id="hole-bore", diameter_mm=22.0, length_mm=8.0, axis_origin_mm=[0.0, 0.0, 0.0]),
                  reader_hole(id="hole-cbore", diameter_mm=32.0, length_mm=4.0, axis_origin_mm=[0.0, 0.0, 8.0])]
        check = cross_check([bored], reader)
        self.assertTrue(check["passed"], check)
        self.assertEqual(check["agreed"], [{"specify_pmi": "holes:13.25:cbore", "reader": "hole-cbore"},
                                           {"specify_pmi": "holes:13.25", "reader": "hole-bore"}])
        self.assertFalse(cross_check([bored], reader[:1])["passed"])

    def test_a_spotface_round_a_counterbore_is_nearest_the_rim(self):
        record = {"diameter": 6.6, "depth": 6.0, "bottom": "through", "location": [0.0, 0.0, 12.0],
                  "axis": [0.0, 0.0, -1.0], "cbore": {"diameter": 11.0, "depth": 5.0},
                  "spotface": {"diameter": 20.0, "depth": 1.0}, "csink": None}
        stepped = specify_pmi.hole({"id": "holes:1", "record": record})
        reader = [reader_hole(id="bore", diameter_mm=6.6, length_mm=6.0, axis_origin_mm=[0.0, 0.0, 0.0]),
                  reader_hole(id="cbore", diameter_mm=11.0, length_mm=5.0, axis_origin_mm=[0.0, 0.0, 6.0]),
                  reader_hole(id="spotface", diameter_mm=20.0, length_mm=1.0, axis_origin_mm=[0.0, 0.0, 11.0])]
        self.assertTrue(cross_check([stepped], reader)["passed"])

    def test_countersinks_behind_a_land_are_kept(self):
        # Specify PMI 0.4.0's record of a Ø6 through hole in a 20 mm plate with a Ø13 x 98.8°
        # countersink at z = 10 and, at z = -10, a Ø14 x 90° countersink round a Ø8 x 1 land. It names
        # the land as the hole's spotface and the hole's depth as its bore alone.
        h = {"id": "holes:8.9", "family": "holes", "faces": [8, 9], "record": {
            "axis": [0.0, 0.0, 1.0], "location": [0.0, 0.0, -7.0], "diameter": 6.0, "depth": 13.0,
            "bottom": "through", "cbore": None, "spotface": {"diameter": 8.0, "depth": 1.0, "faces": [9]},
            "csink": None, "bore_faces": [8]}}
        sinks = [{"family": "countersinks", "faces": [6], "record": {
                      "axis": [0.0, 0.0, -1.0], "location": [0.0, 0.0, 10.0], "major_diameter": 13.0,
                      "drill_diameter": 6.0, "included_angle": 98.8, "depth": 2.9999}},
                 {"family": "countersinks", "faces": [7], "record": {
                      "axis": [0.0, 0.0, 1.0], "location": [0.0, 0.0, -10.0], "major_diameter": 14.0,
                      "drill_diameter": 8.0, "included_angle": 90.0, "depth": 3.0}}]
        faces = {6: {"centroid": [0.0, 0.0, 8.684271]}, 7: {"centroid": [0.0, 0.0, -8.636364]},
                 8: {"centroid": [0.0, 0.0, 0.500069]}, 9: {"centroid": [0.0, 0.0, -6.5]}}
        got = specify_pmi.hole(h, faces, sinks)
        self.assertEqual([(c["major_diameter_mm"], c["end"]) for c in got["countersinks"]],
                         [(13.0, "far"), (14.0, "near")])
        # Nor does a countersink round a Ø8 drill at its far end, where it has no Ø8 land: that is
        # another hole's.
        other = {"family": "countersinks", "faces": [11], "record": {
            "axis": [0.0, 0.0, -1.0], "location": [0.0, 0.0, 10.0], "major_diameter": 14.0,
            "drill_diameter": 8.0, "included_angle": 90.0, "depth": 3.0}}
        faces[11] = {"centroid": [0.0, 0.0, 8.6]}
        self.assertEqual([c["major_diameter_mm"] for c in specify_pmi.hole(h, faces, [other, sinks[1]])["countersinks"]],
                         [14.0])
        # A Ø6 hole with no Ø8 land still does not take the Ø8 drill's countersink.
        bare = {**h, "record": {**h["record"], "spotface": None, "depth": 14.0}}
        self.assertEqual([c["major_diameter_mm"] for c in specify_pmi.hole(bare, faces, sinks)["countersinks"]],
                         [13.0])

    def test_a_countersink_with_no_axis_joins_no_hole(self):
        sink = {"family": "countersinks", "faces": [13], "record": {
            "axis": [0.0, 0.0, 0.0], "location": [0.0, 0.0, 0.0], "major_diameter": 14.0,
            "drill_diameter": 8.0, "included_angle": 90.0, "depth": 3.0}}
        hole = specify_pmi.hole({"id": "holes:8", "record": {
            "diameter": 8.0, "depth": 7.0, "bottom": "through", "location": [0.0, 0.0, 10.0],
            "axis": [0.0, 0.0, -1.0], "cbore": None, "spotface": None, "csink": None, "bore_faces": [10]}},
            {10: {"centroid": [0.0, 0.0, 6.5]}}, [sink])
        self.assertEqual(hole["countersinks"], [])

    def test_a_countersink_opening_the_next_hole_across_a_gap_stays_off_a_facing_spotface(self):
        # As specify-pmi 0.4.0 reads a Ø8 and a Ø6 through hole on one axis either side of a 1 mm gap,
        # the Ø8 countersunk Ø14 x 90° into the gap and the Ø6 spotfaced Ø8 x 1 facing it, and the
        # same part mirrored: the countersink points into the Ø8 hole, away from the Ø6.
        for six, eight, sink, faces in (
                ({"location": [0.0, 0.0, -1.0], "axis": [0.0, 0.0, -1.0], "spotface_faces": [12], "bore_faces": [11]},
                 {"location": [0.0, 0.0, 10.0], "axis": [0.0, 0.0, -1.0], "bore_faces": [10]},
                 {"faces": [13], "axis": [0.0, 0.0, 1.0], "location": [0.0, 0.0, 0.0]},
                 {10: {"centroid": [0.0, 0.0, 6.5]}, 11: {"centroid": [0.0, 0.0, -6.5]},
                  12: {"centroid": [0.0, 0.0, -1.5]}, 13: {"centroid": [0.0, 0.0, 1.363636]}}),
                ({"location": [0.0, 0.0, 0.0], "axis": [0.0, 0.0, 1.0], "spotface_faces": [13], "bore_faces": [10]},
                 {"location": [0.0, 0.0, -11.0], "axis": [0.0, 0.0, 1.0], "bore_faces": [11]},
                 {"faces": [12], "axis": [0.0, 0.0, -1.0], "location": [0.0, 0.0, -1.0]},
                 {10: {"centroid": [0.0, 0.0, 5.5]}, 11: {"centroid": [0.0, 0.0, -7.5]},
                  12: {"centroid": [0.0, 0.0, -2.363636]}, 13: {"centroid": [0.0, 0.0, 0.5]}})):
            cone = {"axis": sink["axis"], "location": sink["location"], "major_diameter": 14.0,
                    "drill_diameter": 8.0, "included_angle": 90.0, "depth": 3.0}
            sinks = [{"family": "countersinks", "faces": sink["faces"], "record": cone}]
            small = specify_pmi.hole({"id": "holes:6", "record": {
                "diameter": 6.0, "depth": 9.0, "bottom": "through", "location": six["location"], "axis": six["axis"],
                "cbore": None, "spotface": {"diameter": 8.0, "depth": 1.0, "faces": six["spotface_faces"]},
                "csink": None, "bore_faces": six["bore_faces"]}}, faces, sinks)
            big = specify_pmi.hole({"id": "holes:8", "record": {
                "diameter": 8.0, "depth": 7.0, "bottom": "through", "location": eight["location"], "axis": eight["axis"],
                "cbore": None, "spotface": None, "csink": {**cone, "faces": sink["faces"]},
                "bore_faces": eight["bore_faces"]}}, faces, sinks)
            self.assertEqual(small["countersinks"], [])
            self.assertEqual([(c["major_diameter_mm"], c["end"]) for c in big["countersinks"]], [(14.0, "far")])

    def test_every_recess_and_a_countersink_are_kept(self):
        # As specify-pmi 0.4.0 reads recessed_holes.step: a Ø6 hole counterbored Ø12 x 3 at both ends, a Ø4
        # hole under a Ø8 x 2 counterbore and a Ø12 x 2 step, and a Ø6 hole countersunk Ø12 x 90°.
        both = specify_pmi.hole({"id": "holes:8.12.20", "record": {
            "diameter": 6.0, "depth": 14.0, "bottom": "through", "location": [15.0, 0.0, 10.0],
            "axis": [0.0, 0.0, -1.0], "cbore": {"diameter": 12.0, "depth": 3.0, "faces": [8, 12]},
            "spotface": None, "csink": None}}, {8: {"centroid": [15.0, -6.0, 8.5]}, 12: {"centroid": [15.0, -6.0, -8.5]}})
        reader = [reader_hole(id="bottom", diameter_mm=12.0, length_mm=3.0, axis_origin_mm=[15.0, 0.0, -10.0]),
                  reader_hole(id="bore", diameter_mm=6.0, length_mm=14.0, axis_origin_mm=[15.0, 0.0, -7.0]),
                  reader_hole(id="top", diameter_mm=12.0, length_mm=3.0, axis_origin_mm=[15.0, 0.0, 7.0])]
        check = cross_check([both], reader)
        self.assertTrue(check["passed"], check)
        self.assertEqual([r["end"] for r in both["recesses"]], ["near", "far"])
        halves = specify_pmi.hole({"id": "holes:8.9.20", "record": {
            "diameter": 6.0, "depth": 17.0, "bottom": "through", "location": [15.0, 0.0, 10.0],
            "axis": [0.0, 0.0, -1.0], "cbore": {"diameter": 12.0, "depth": 3.0, "faces": [8, 9]},
            "spotface": None, "csink": None}}, {8: {"centroid": [15.0, 3.8, 8.5]}, 9: {"centroid": [15.0, -3.8, 8.5]}})
        self.assertEqual([r["end"] for r in halves["recesses"]], ["near"])
        self.assertTrue(cross_check([halves], [
            reader_hole(id="bore", diameter_mm=6.0, length_mm=17.0, axis_origin_mm=[15.0, 0.0, -10.0]),
            reader_hole(id="top", diameter_mm=12.0, length_mm=3.0, axis_origin_mm=[15.0, 0.0, 7.0])])["passed"])
        unequal = specify_pmi.hole({"id": "holes:8.12.20", "record": {
            "diameter": 6.0, "depth": 12.0, "bottom": "through", "location": [15.0, 0.0, 10.0],
            "axis": [0.0, 0.0, -1.0], "cbore": {"diameter": 12.0, "depth": 3.0, "faces": [8]},
            "far_steps": [{"diameter": 10.0, "depth": 5.0, "faces": [12]}],
            "spotface": None, "csink": None}}, {8: {"centroid": [15.0, -6.0, 8.5]}, 12: {"centroid": [15.0, -5.0, -7.5]}})
        self.assertEqual([(r["diameter_mm"], r["end"]) for r in unequal["recesses"]], [(12.0, "near"), (10.0, "far")])
        self.assertTrue(cross_check([unequal], [
            reader_hole(id="bottom", diameter_mm=10.0, length_mm=5.0, axis_origin_mm=[15.0, 0.0, -10.0]),
            reader_hole(id="bore", diameter_mm=6.0, length_mm=12.0, axis_origin_mm=[15.0, 0.0, -5.0]),
            reader_hole(id="top", diameter_mm=12.0, length_mm=3.0, axis_origin_mm=[15.0, 0.0, 7.0])])["passed"])
        stepped = specify_pmi.hole({"id": "holes:6.10.19", "record": {
            "diameter": 4.0, "depth": 16.0, "bottom": "through", "location": [0.0, -10.0, 10.0],
            "axis": [0.0, 0.0, -1.0], "cbore": {"diameter": 8.0, "depth": 2.0, "faces": [19]}, "spotface": None,
            "outer_steps": [{"diameter": 12.0, "depth": 2.0, "faces": [6]}], "csink": None}})
        reader = [reader_hole(id="bore", diameter_mm=4.0, length_mm=16.0, axis_origin_mm=[0.0, -10.0, -10.0]),
                  reader_hole(id="cbore", diameter_mm=8.0, length_mm=2.0, axis_origin_mm=[0.0, -10.0, 6.0]),
                  reader_hole(id="step", diameter_mm=12.0, length_mm=2.0, axis_origin_mm=[0.0, -10.0, 8.0])]
        self.assertTrue(cross_check([stepped], reader)["passed"])
        self.assertFalse(cross_check([stepped], reader[:2])["passed"])
        sunk = specify_pmi.hole({"id": "holes:13", "record": {
            "diameter": 6.0, "depth": 17.0, "bottom": "through", "location": [0.0, 10.0, 7.0],
            "axis": [0.0, 0.0, -1.0], "cbore": None, "spotface": None,
            "csink": {"major_diameter": 12.0, "included_angle": 90.0, "depth": 3.0, "faces": [9]}}})
        self.assertEqual(sunk["countersinks"],
                         [{"major_diameter_mm": 12.0, "included_angle_deg": 90.0, "depth_mm": 3.0, "end": "near"}])
        self.assertEqual(stepped["countersinks"], [])
        # As specify-pmi 0.4.0 reads double_countersink.step: one countersink record, a cone at each end.
        twice = specify_pmi.hole({"id": "holes:8", "record": {
            "diameter": 6.0, "depth": 14.0, "bottom": "through", "location": [0.0, 0.0, 7.0],
            "axis": [0.0, 0.0, -1.0], "cbore": None, "spotface": None,
            "csink": {"location": [0.0, 0.0, 10.0], "major_diameter": 12.0, "included_angle": 90.0, "depth": 3.0,
                      "faces": [6, 7]}}}, {6: {"centroid": [0.0, 0.0, 8.666667]}, 7: {"centroid": [0.0, 0.0, -8.666667]}})
        self.assertEqual([c["end"] for c in twice["countersinks"]], ["near", "far"])
        self.assertTrue(specify_pmi.describe_hole(twice).endswith(
            ", countersunk Ø12 x 90° 3 deep, countersunk Ø12 x 90° 3 deep at the far end"))
        # As specify-pmi 0.4.0 reads unequal_countersinks.step: the hole has the Ø13 one, and the Ø12
        # one at the other end comes only as a countersink feature on its axis.
        faces = {6: {"centroid": [0.0, 0.0, 8.666667]}, 7: {"centroid": [0.0, 0.0, -8.666667]}, 8: {"centroid": [0.0, 0.0, 0.0]},
                 10: {"centroid": [0.0, 0.0, 1.0]}}
        sinks = [{"family": "countersinks", "faces": [6], "record": {
                      "axis": [0.0, 0.0, -1.0], "location": [0.0, 0.0, 10.0], "major_diameter": 12.0,
                      "drill_diameter": 6.0, "included_angle": 90.0, "depth": 3.0}},
                 {"family": "countersinks", "faces": [7], "record": {
                      "axis": [0.0, 0.0, 1.0], "location": [0.0, 0.0, -10.0], "major_diameter": 13.0,
                      "drill_diameter": 6.0, "included_angle": 98.8, "depth": 2.9999}},
                 {"family": "countersinks", "faces": [9], "record": {
                      "axis": [0.0, 0.0, 1.0], "location": [5.0, 0.0, -10.0], "major_diameter": 12.0,
                      "drill_diameter": 6.0, "included_angle": 90.0, "depth": 3.0}},
                 {"family": "countersinks", "faces": [10], "record": {
                      "axis": [0.0, 0.0, 1.0], "location": [0.0, 0.0, 0.0], "major_diameter": 14.0,
                      "drill_diameter": 8.0, "included_angle": 90.0, "depth": 3.0}}]
        unequal = specify_pmi.hole({"id": "holes:8", "record": {
            "diameter": 6.0, "depth": 14.0, "bottom": "through", "location": [0.0, 0.0, -7.0], "axis": [0.0, 0.0, 1.0],
            "cbore": None, "spotface": None, "bore_faces": [8],
            "csink": {"axis": [0.0, 0.0, 1.0], "location": [0.0, 0.0, -10.0], "major_diameter": 13.0,
                      "included_angle": 98.8, "depth": 2.9999, "faces": [7]}}}, faces, sinks)
        self.assertEqual([(c["major_diameter_mm"], c["end"]) for c in unequal["countersinks"]],
                         [(13.0, "near"), (12.0, "far")])
        # A blind hole coming up from the bottom on the same axis keeps only its own countersink, and
        # so does a through hole on the same axis further along.
        blind = specify_pmi.hole({"id": "holes:7", "record": {
            "diameter": 6.0, "depth": 5.0, "bottom": "flat", "location": [0.0, 0.0, -7.0], "axis": [0.0, 0.0, 1.0],
            "cbore": None, "spotface": None, "bore_faces": [8],
            "csink": {"axis": [0.0, 0.0, 1.0], "location": [0.0, 0.0, -10.0], "major_diameter": 13.0,
                      "included_angle": 98.8, "depth": 2.9999, "faces": [7]}}}, faces, sinks)
        self.assertEqual([c["major_diameter_mm"] for c in blind["countersinks"]], [13.0])
        short = specify_pmi.hole({"id": "holes:8", "record": {
            "diameter": 6.0, "depth": 5.0, "bottom": "through", "location": [0.0, 0.0, -7.0], "axis": [0.0, 0.0, 1.0],
            "cbore": None, "spotface": None, "bore_faces": [8], "csink": None}}, faces, sinks)
        self.assertEqual([c["major_diameter_mm"] for c in short["countersinks"]], [13.0])
        # A plain Ø6 through hole 1 mm short of a Ø8 hole's Ø14 countersink on its axis does not take it.
        plain = specify_pmi.hole({"id": "holes:10", "record": {
            "diameter": 6.0, "depth": 6.0, "bottom": "through", "location": [0.0, 0.0, -7.0], "axis": [0.0, 0.0, 1.0],
            "cbore": None, "spotface": None, "bore_faces": [8], "csink": None}}, faces, [sinks[3]])
        self.assertEqual(plain["countersinks"], [])
        # Specify PMI rounding the bore's depth down a little still keeps the far end's countersink.
        rounded = specify_pmi.hole({"id": "holes:9", "record": {
            "diameter": 6.0, "depth": 13.98, "bottom": "through", "location": [0.0, 0.0, -7.0], "axis": [0.0, 0.0, 1.0],
            "cbore": None, "spotface": None, "bore_faces": [8], "csink": None}}, faces, sinks)
        self.assertEqual(sorted((c["major_diameter_mm"], c["end"]) for c in rounded["countersinks"]),
                         [(12.0, "far"), (13.0, "near")])
        with self.assertRaises(specify_pmi.SpecifyPmiError):
            specify_pmi.countersinks(
                {"axis": [0.0, 0.0, -1.0], "location": [0.0, 0.0, 7.0],
                 "csink": {"major_diameter": 12.0, "included_angle": 90.0, "depth": 3.0, "faces": [6]}}, {})
        self.assertEqual(specify_pmi.describe_hole(both),
                         "the Ø6 hole 14 deep through at (15, 0, 10), recessed Ø12 x 3, recessed Ø12 x 3 at the far end")
        self.assertTrue(specify_pmi.describe_hole(sunk).endswith(", countersunk Ø12 x 90° 3 deep"))

    def test_a_hole_only_one_side_finds_is_a_finding(self):
        self.assertEqual(cross_check([], [reader_hole()])["only_reader"], ["hole-1"])
        self.assertEqual(cross_check([pmi_hole()], [])["only_specify_pmi"], ["holes:6"])


@unittest.skipUnless(ENGINE, "set LSH_SPECIFY_PMI_TEST_BIN to the pinned specify-pmi release binary")
class RealEngine(unittest.TestCase):
    def test_the_plate_hole_matches_the_hub_reader(self):
        from lightspeed_agent.hub import Hub

        result = specify_pmi.analyse(Path(ENGINE), PLATE)
        [hole] = result["holes"]
        self.assertEqual((hole["diameter_mm"], hole["depth_mm"], hole["through"]), (20.0, 10.0, True))
        self.assertIn("part.material", {q["id"] for q in result["questions"]})
        with tempfile.TemporaryDirectory() as folder:
            hub = Hub(Path(folder) / "data", "shop", "tester", lsh=lsh_path())
            check = cross_check(result["holes"], specify_pmi.reader_features(hub, "plate", PLATE))
        self.assertTrue(check["passed"], check)

    def test_coaxial_blind_holes_match_the_hub_reader(self):
        from lightspeed_agent.hub import Hub

        for name in ("round_web.step", "two_blind_holes.step"):
            result = specify_pmi.analyse(Path(ENGINE), FIXTURES / name)
            with tempfile.TemporaryDirectory() as folder:
                hub = Hub(Path(folder) / "data", "shop", "tester", lsh=lsh_path())
                check = cross_check(result["holes"], specify_pmi.reader_features(hub, "part", FIXTURES / name))
            self.assertTrue(check["passed"], (name, check))
            self.assertEqual(len(check["agreed"]), 2, name)

    def test_every_recess_matches_the_hub_reader(self):
        from lightspeed_agent.hub import Hub

        step = FIXTURES / "recessed_holes.step"
        result = specify_pmi.analyse(Path(ENGINE), step)
        with tempfile.TemporaryDirectory() as folder:
            hub = Hub(Path(folder) / "data", "shop", "tester", lsh=lsh_path())
            # The countersink's cone is outside exact measurement, so the worker refuses to cross-check
            # this part; the reader's cylinders are still compared here, past that refusal.
            with self.assertRaisesRegex(specify_pmi.SpecifyPmiError, "CONICAL_SURFACE"):
                specify_pmi.reader_features(hub, "part", step)
            hub.create_part("part", "part").require()
            [digest] = hub.add_artifact(step, "model/step").require().artifacts
            revision = hub.create_revision("part", artifacts={"geometry": digest}).require()
            inspected = hub.inspect_geometry(revision.metadata["revision"]).require()
            check = cross_check(result["holes"], inspected.metadata["features"])
        self.assertTrue(check["passed"], check)
        self.assertEqual(len(check["agreed"]), 9)
        self.assertEqual([h["countersinks"] for h in result["holes"] if h["countersinks"]],
                         [[{"major_diameter_mm": 12.0, "included_angle_deg": 90.0, "depth_mm": 3.0, "end": "near"}]])
        self.assertEqual([r["end"] for h in result["holes"] for r in h["recesses"]].count("far"), 1)

    def test_a_countersink_at_both_ends_is_kept_twice(self):
        [hole] = specify_pmi.analyse(Path(ENGINE), FIXTURES / "double_countersink.step")["holes"]
        self.assertEqual([c["end"] for c in hole["countersinks"]], ["near", "far"])

    def test_unequal_countersinks_at_the_two_ends_are_both_kept(self):
        [hole] = specify_pmi.analyse(Path(ENGINE), FIXTURES / "unequal_countersinks.step")["holes"]
        self.assertEqual([(c["major_diameter_mm"], c["included_angle_deg"], c["end"]) for c in hole["countersinks"]],
                         [(13.0, 98.8, "near"), (12.0, 90.0, "far")])

    def test_pmi_it_wrote_is_read_back_as_file_requirements(self):
        with tempfile.TemporaryDirectory() as folder:
            work = Path(folder)
            answers = work / "answers.json"
            answers.write_text(json.dumps({"part.material": "Aluminium 6061-T6", "part.surface_finish": "Ra 1.6"}))
            written = work / "plate_pmi.step"
            specify_pmi.run(specify_pmi.pinned(Path(ENGINE), specify_pmi.SPECIFY_PMI_SHA256),
                            ["write", str(PLATE), str(answers), "--output", str(written)], work, 60)
            result = specify_pmi.analyse(Path(ENGINE), written)
        requirements = [d["requirement"] for d in result["requirements"]]
        self.assertIn({"kind": "material", "spec": "Aluminium 6061-T6"}, requirements)
        self.assertIn({"kind": "note", "text": "surface finish: Ra 1.6"}, requirements)
        self.assertIn("part.surface_finish_unit", {q["id"] for q in result["questions"]})
        self.assertNotIn("part.material", {q["id"] for q in result["questions"]})

    def test_file_pmi_is_recorded_quoting_the_file_and_gaps_become_questions(self):
        from lightspeed_agent.hub import Hub

        with tempfile.TemporaryDirectory() as folder:
            work = Path(folder)
            answers = work / "answers.json"
            answers.write_text(json.dumps({"part.material": "Aluminium 6061-T6", "part.surface_finish": "Ra 1.6"}))
            written = work / "plate_pmi.step"
            specify_pmi.run(specify_pmi.pinned(Path(ENGINE), specify_pmi.SPECIFY_PMI_SHA256),
                            ["write", str(PLATE), str(answers), "--output", str(written)], work, 60)
            hub = Hub(work / "data", "shop", "tester", lsh=lsh_path())
            hub._command(["create-part", "--", "plate", "Plate"]).require()
            [digest] = hub.add_artifact(written, "model/step").require().artifacts
            revision = hub._command(["create-revision", f"--artifact=geometry={digest}", "--", "plate"]).require()
            revision = revision.metadata["revision"]
            with self.assertRaises(specify_pmi.SpecifyPmiError):
                specify_pmi.record(hub, Path(ENGINE), revision, PLATE)
            first = specify_pmi.record(hub, Path(ENGINE), revision, written)
            again = specify_pmi.record(hub, Path(ENGINE), revision, written)
            state = hub.state()
        self.assertTrue(first["reader_check"]["passed"], first)
        recorded = [state["requirements"][r] for r in first["requirements"]]
        kinds = {r["content"]["requirement"]["kind"]: r for r in recorded}
        self.assertEqual(kinds["material"]["content"]["requirement"]["spec"], "Aluminium 6061-T6")
        self.assertEqual(kinds["note"]["content"]["requirement"]["text"], "surface finish: Ra 1.6")
        self.assertIn("LENGTH_MEASURE(1.6)", kinds["note"]["content"]["source"]["excerpt"])
        for r in recorded:
            self.assertIsNone(r["confirmed_by"])
            self.assertEqual(r["content"]["source"]["artifact"], digest)
        texts = {state["questions"][q]["content"]["text"]: state["questions"][q] for q in first["questions"]}
        self.assertNotIn("The file does not state part.material.", texts)
        tolerance = texts["The file does not state part.general_tolerance."]
        self.assertIn("'ISO 2768-m', a tool suggestion and not a requirement", tolerance["content"]["source"]["text"])
        self.assertIn("The file does not state hole.function:holes:6 for the Ø20 hole 10 deep through at (0, 0, 5).", texts)
        self.assertTrue([t for t in texts if "surface_finish_unit" in t], texts)
        self.assertEqual((again["requirements"], again["questions"]), ([], []))
        self.assertEqual(len(state["requirements"]), len(first["requirements"]))

    def written_revision(self, hub, work: Path, step: Path, answers: dict, name: str,
                         parent: str | None = None) -> tuple[str, Path]:
        edits = work / f"{name}.json"
        edits.write_text(json.dumps({"fill": answers}))
        written = work / f"{name}.step"
        specify_pmi.run(specify_pmi.pinned(Path(ENGINE), specify_pmi.SPECIFY_PMI_SHA256),
                        ["write", str(step), str(edits), "--output", str(written)], work, 60)
        [digest] = hub.add_artifact(written, "model/step").require().artifacts
        child = [f"--parent={parent}"] if parent else []
        revision = hub._command(["create-revision", f"--artifact=geometry={digest}", *child, "--", "plate"]).require()
        return revision.metadata["revision"], written

    def test_a_feature_tolerance_is_recorded_quoting_its_callout(self):
        from lightspeed_agent.hub import Hub

        with tempfile.TemporaryDirectory() as folder:
            work = Path(folder)
            hub = Hub(work / "data", "shop", "tester", lsh=lsh_path())
            hub._command(["create-part", "--", "plate", "Plate"]).require()
            revision, written = self.written_revision(hub, work, PLATE, {"hole.function:holes:6": "fit:H7"}, "h7")
            first = specify_pmi.record(hub, Path(ENGINE), revision, written)
            state = hub.state()
        notes = [state["requirements"][r]["content"] for r in first["requirements"]]
        [fit] = [n for n in notes if n["requirement"]["kind"] == "note"]
        self.assertEqual(fit["requirement"]["text"], "\u230020 H7 on faces [6]")
        self.assertIn("DRAUGHTING_CALLOUT('\\X2\\2300\\X0\\20 H7'", fit["source"]["excerpt"])
        texts = [state["questions"][q]["content"]["text"] for q in first["questions"]]
        self.assertFalse([t for t in texts if "H7" in t or "hole.function" in t], texts)

    def test_a_later_revision_asks_again_about_a_changed_hole_and_a_changed_material(self):
        from lightspeed_agent.hub import Hub

        with tempfile.TemporaryDirectory() as folder:
            work = Path(folder)
            hub = Hub(work / "data", "shop", "tester", lsh=lsh_path())
            hub._command(["create-part", "--", "plate", "Plate"]).require()
            first, step = self.written_revision(hub, work, PLATE, {"part.material": "6082-T6"}, "first")
            specify_pmi.record(hub, Path(ENGINE), first, step)
            later, step = self.written_revision(hub, work, FIXTURES / "blind_hole.step",
                                                {"part.material": "7075-T6"}, "later", first)
            second = specify_pmi.record(hub, Path(ENGINE), later, step)
            state = hub.state()
        materials = [r["content"]["requirement"]["spec"] for r in state["requirements"].values()
                     if r["content"]["requirement"]["kind"] == "material"]
        self.assertEqual(materials, ["6082-T6"])
        texts = [state["questions"][q]["content"]["text"] for q in second["questions"]]
        self.assertTrue([t for t in texts if "7075-T6" in t and "6082-T6" in t and t.endswith("which holds?")], texts)
        self.assertTrue([t for t in texts if t.startswith("The file does not state hole.function:")
                         and "for the Ø10 hole 15 deep at" in t], texts)


if __name__ == "__main__":
    unittest.main()
