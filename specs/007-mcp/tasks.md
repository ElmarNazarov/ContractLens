# Tasks: MCP server

| Task | Requirement | Verification |
|---|---|---|
| Implement and test CL-FR-33 | CL-FR-33 | `integrations/mcp/tests/test_tools.py::test_tools_lifecycle`; `integrations/mcp/tests/test_tools.py::test_streamable_http_requires_api_token` |
| Typed outputs, text fallback, whole tool set, staleness | CL-FR-33 | `integrations/mcp/tests/test_surface.py::test_output_schemas_declare_the_documented_enums`; `integrations/mcp/tests/test_surface.py::test_whole_tool_set_and_staleness` |
| Caps and paging | CL-FR-33 | `integrations/mcp/tests/test_surface.py::test_drift_with_many_changes_is_paged_not_cut`; `::test_project_contents_forward_cursors`; `::test_byte_cap_reports_the_rest` |
| stdio session and host config docs | CL-FR-33 | `integrations/mcp/tests/test_surface.py::test_stdio_session`; `::test_readme_config_snippets_are_valid` |
| Implement and test CL-T-30 | CL-T-30 | `scripts/conformance.py`; `integrations/mcp/tests/test_surface.py::test_team_tokens_scope_tools_and_resources`; `sdk/python/tests/test_sdk.py::test_team_tokens_scope_projects`; `integrations/mcp/tests/test_tools.py::test_tools_lifecycle`; `sdk/python/tests/test_sdk.py::test_sdk_lifecycle`; `scripts/e2e.sh` |
