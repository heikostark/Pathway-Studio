# Pathway Studio

Desktop frontend (Rust + egui) for viewing, editing and analysing biological pathways, built on `pathwaykit` 0.10 (crates.io).

    cargo run --release

Formats: SBML (FBC), KGML, BioPAX, GPML, COBRA JSON, pathwaykit native JSON (open, merge, save; drag & drop works).
Map: drag nodes, drag background to pan, wheel to zoom, right-click for actions. Ctrl+Z/Y, Ctrl+S, Ctrl+O, Del.
Also: Metatool files, elementary modes, KEGG map sets (folder), colour palettes, label/element styling, line-routing options, image export (PNG/JPEG/SVG). The theme follows the system (View → Theme to override).
Analysis: FBA (+ flux overlay), FVA, reaction/gene knock-out scans, shortest path, scope, dead ends, cycles, components, stoichiometry.
On Linux you may need the usual windowing libs (X11/Wayland, and optionally GTK or xdg-portal for file dialogs).

## Settings (INI)
Theme, colour palette, line routing, layout / hub options, SVG options and the list of recent files are saved automatically to
`<config dir>/pathway-studio/settings.ini` (Linux `~/.config`, Windows `%APPDATA%`, macOS `~/Library/Application Support`).
Set `PATHWAY_STUDIO_CONFIG=/path/file.ini` to use another file. The file is plain text and can be edited by hand.

## Large networks
View → Layout & hub options: group by compartment (blocks with frames), hide hub metabolites (compounds in ≥ N reactions, e.g. ATP, NADH, H₂O),
or lay out without hubs and put them in a column. Genes without stoichiometry are placed around their reactions in big models.

## Elementary modes
Filter by substrate (consumed) and product (formed); with both chosen each mode shows its yield (product per substrate) and the list can be sorted by it.
"Cancel" discards the result; the background calculation itself ends at the latest at the time limit (pathwaykit has no cancel hook yet).

## SVG export
File → Save map as image → SVG options: font family, page size (A5, A4, A3, Letter, custom mm), orientation, margin, legend, transparent background.

## Command line and MCP server (no GUI)
`cargo build --release` also builds two small programs without a window:

- `pathway-cli <command> <file> [--option value]` – info, convert, fba, fva, knockouts, efm (substrate/product filter + yield), path, scope, cycles, components, dead_ends, hubs. JSON on stdout (`--text` = compact). `pathway-cli --help` lists all options.
- `pathway-mcp` – MCP server (JSON-RPC over stdin/stdout) with the same tools. `pathway-cli mcp-config` prints the entry for an MCP client:
  `{"mcpServers": {"pathway": {"command": "/path/to/pathway-mcp"}}}`

Image export of the map stays in the GUI program: `pathway-studio model.xml --export-image out.png|jpg|svg`.
