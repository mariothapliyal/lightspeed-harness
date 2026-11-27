# Guide for AI agents

This repository is the Lightspeed engineering-agent harness: a standalone product of Lightspeed Metal Limited. It is in the design phase.

## Rules

- Read [docs/README.md](docs/README.md) first. Design decisions are not final until Mario approves them.
- State only what was observed. Say whether code was run or only read, and give the commit.
- Share only links that were opened and confirmed real.
- The harness is customer-agnostic, from hobbyists to industry professionals. Do not design for, or name, a guessed customer segment.
- Any costing shows all costs, ex GST first with incl GST alongside.
- Every document under `docs/` starts with YAML frontmatter: `title`, `status`, `last_updated_utc`.
- Changes land through pull requests. Run `python3 scripts/check_docs.py` before pushing.
