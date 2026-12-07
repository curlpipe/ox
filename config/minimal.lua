-- A small Ox configuration showing a few common customisations.

-- Keep the cursor on the current line when it reaches either end.
document.wrap_cursor = false

-- Use the same colour for highlights and status text.
colors.highlight = {150, 70, 200}
colors.status_fg = colors.highlight

-- Super minimal status line --
status_line:add_part("  {file_name}{modified}  │") -- The left side of the status line
status_line:add_part("│  {cursor_y} / {line_count}  ")  -- The right side of the status line

-- Enable bracket / quote pairs and autoindentation for a slick code editing experience!
load_plugin("pairs.lua")
load_plugin("autoindent.lua")
