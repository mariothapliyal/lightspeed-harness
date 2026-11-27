---
title: "Backplane KiCad fork — source review"
status: Current
last_updated_utc: "2026-11-27"
---

# Backplane KiCad fork

Source: [official repository](https://github.com/BackplaneWorks/Backplane_KiCad); reviewed checkout: `516c414667ec7543190cbdde800dfd4179c9576f`.

The stable KiCad base adds a headless API server over the same protobuf command types used by desktop. The data boundary is native schematic/PCB/footprint plus optional companion metadata. Read `api/proto/board/board_commands.proto`, `eeschema/api/api_handler_sch.cpp`, and `pcbnew/api/api_handler_board.cpp`. The latter registers `GetBoardStackup` but not `UpdateBoardStackup`, a concrete example of advertised schema not equalling deployed capability. The IPC contract states one project per server and interactive editor actions can return unimplemented. ERC and DRC use separate CLI commands, not this IPC path.

**Works in design:** headless deterministic edit and review are independent; stable native format remains readable without fork-only metadata. Companion files can detach from a revision, and separate commands running in processes have to agree on which saved revision was checked. Tests include stock CLI save/reopen and `scripts/backplane-sketch-router-ipc-regression.py`; not run (requires built backported/native KiCad). No mechanical kernel, motion planning, or guard on our order workflow.

**Decision:** discover runnable capabilities from a qualified adapter/profile, not merely schema; verify and hash each persisted candidate after native round-trip, and explicitly report any unsupported action.
