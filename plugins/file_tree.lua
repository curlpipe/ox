--[[
File Tree v0.1

Browse the current project with Ctrl+Space. Enter expands a folder or
opens a file. Ctrl+Enter changes the project root to the selected folder.
N creates, M moves and C copies. Type a relative path directly in the tree.
Enter confirms the destination. Esc restores the previous view.

Example .oxrc settings (defaults are listed below)

    load_plugin("file_tree.lua")
    file_tree = {
        side = "right",       -- left/right use columns, up/down use rows
        size = "25%",         -- or 30 for a fixed size
        show_hidden = false,
        open_on_project = false, -- only open with the toggle key
        move_focus_to_file = false,
        theme = { bg = "#172332", selection_bg = "#204080" },
        keys = { new = "a" },
    }

Use fg, bg, selection_fg and selection_bg for rows. With language_icons
enabled, override individual icon colours by name, e.g. file_tree.theme.red.
Ox 0.8.0's colors.file_tree_* names refer to the same theme entries.
]]--

-- load_plugin queues this script until the configuration has finished.
local options = file_tree or {}
file_tree = setmetatable(options, {__index = {
    side = "left", size = options.width or 30, indent = 2,
    min_width = 1, min_height = 1, open_on_project = true,
    show_hidden = true, hidden_first = true, folders_first = true,
    move_focus_to_file = true, icons = false, language_icons = true,
}})
local tree = file_tree
local keys = setmetatable(tree.keys or {}, {__index = {
    toggle = "ctrl_space", new = "n", copy = "c", move = "m", delete = "d",
    open = "enter", change_root = "ctrl_enter",
}})
-- Apply defaults only to missing entries, so partial themes work too.
tree.theme = setmetatable(tree.theme or {}, {__index = {
    bg = colors.editor_bg,
    fg = colors.editor_fg,
    selection_fg = colors.selection_fg,
    selection_bg = colors.selection_bg,
    red = {240, 104, 89},
    orange = {240, 142, 89},
    yellow = {240, 237, 89},
    green = {89, 240, 169},
    lightblue = {89, 225, 240},
    darkblue = {89, 149, 240},
    purple = {139, 89, 240},
    pink = {215, 89, 240},
    brown = {158, 94, 94},
    grey = {150, 144, 201},
}})
local split_id = "ox.file_tree"
local ui, rows, items, expanded, children
local selected, offset
local input, editing, shortcuts

-- Group by visibility and type before sorting names alphabetically.
local function before(a, b)
    local ah, bh = a.name:sub(1, 1) == ".", b.name:sub(1, 1) == "."
    if tree.hidden_first and ah ~= bh then return ah end
    if tree.folders_first and a.dir ~= b.dir then return a.dir end
    return a.name < b.name
end

-- Only read expanded directories. A refresh drops cached listings but
-- preserves expansion and selects the same path when it still exists.
local function rebuild(wanted)
    local root = editing and editing.root or editor.project_root
    items = {{name = "..", path = editor:parent_path(root), dir = true, depth = 0}}
    local function visit(item, depth)
        item.depth = depth
        items[#items + 1] = item
        if item.path == wanted then selected = #items end
        -- The pending entry belongs to the view only, never the directory cache.
        if editing and item.path == editing.folder then
            items[#items + 1] = {pending = true, depth = depth + 1}
            selected = #items
        end
        if not item.dir or not expanded[item.path] then return end
        if not children[item.path] then
            -- An inaccessible directory should not hide its siblings.
            local ok, entries = pcall(editor.read_dir, editor, item.path, tree.icons and tree.language_icons)
            if not ok then
                expanded[item.path] = nil
                editor:display_error(tostring(entries):match("^[^\n]+"))
                return
            end
            table.sort(entries, before)
            children[item.path] = entries
        end
        for _, child in ipairs(children[item.path]) do
            if tree.show_hidden or (not child.hidden and child.name:sub(1, 1) ~= ".") then
                visit(child, depth + 1)
            end
        end
    end
    visit({path = root, name = root:match("[^/\\]+$") or root, dir = true}, 0)
end

local function icon(item)
    if not tree.icons then return "" end
    if tree.language_icons and item.icon then
        return item.icon .. " ", tree.theme[item.color]
    end
    local hidden = item.name:sub(1, 1) == "."
    if not item.dir then return hidden and "󰘓  " or "󰈤  " end
    if expanded[item.path] then return "󰷏  " end
    return hidden and item.name ~= ".." and "󱞞  " or "󰉖  "
end

local activate

-- Reuse the visible rows, regardless of how many files are expanded.
-- An optional transparent label colours just the language icon.
local function draw()
    local width, height = ui:width(), ui:height()
    if height == 0 then return end
    selected = math.max(1, math.min(selected, #items))
    offset = math.max(0, math.min(offset, selected - 1, #items - height))
    offset = math.max(offset, selected - height)
    -- One reusable input. Park it just below the viewport while browsing.
    if not editing then input:set_style {y = height} end
    for i = 1, height do
        if not rows[i] then
            local function click()
                if not editing and items[offset + i] then
                    selected = offset + i
                    draw()
                    activate(false)
                end
            end
            local label = ui:text {y = i - 1, width = "100%", height = 1}
            local badge = ui:text {y = i - 1, height = 1}
            label:on("click", click)
            badge:on("click", click)
            rows[i] = {label = label, badge = badge}
        end
        local row, item = rows[i], items[offset + i]
        local active = offset + i == selected
        local prefix, tint = "", nil
        local pending = item and item.pending
        if pending or row.pending then
            -- Don't let the labels cover the input or intercept its clicks.
            local y = pending and height or i - 1
            row.label:set_style {y = y}
            row.badge:set_style {y = y}
            row.pending = pending
        end
        if pending then
            local indent = math.min(item.depth * tree.indent, width - 1)
            input:set_style {
                y = i - 1, x = indent, width = width - indent,
            }
            item = nil
        elseif item then
            local glyph, colour = icon(item)
            prefix, tint = (" "):rep(math.min(item.depth * tree.indent, width)) .. glyph, colour
        end
        -- Moving one step usually changes just two highlights and no text.
        if row.active ~= active then
            row.active = active
            row.label:set_style {
                fg = active and tree.theme.selection_fg or tree.theme.fg,
                bg = active and tree.theme.selection_bg or tree.theme.bg,
            }
        end
        if row.item ~= item or row.prefix ~= prefix then
            row.item, row.prefix = item, prefix
            row.label:set_text(item and prefix .. item.name or "")
            if tint then row.badge:set_style {fg = tint} end
            row.badge:set_text(tint and prefix or "")
        end
    end
end

local function change_root(path)
    if not path then return end
    local old = editor.project_root
    editor.project_root = path
    expanded[editor.project_root] = true
    selected, offset = 2, 0
    rebuild(old)
    draw()
end

activate = function(enter_folder)
    local item = items[selected]
    if item.dir and item.path and not editor:is_directory(item.path) then
        children, selected = {}, 2
        rebuild()
        draw()
        return editor:display_error("Folder moved or unavailable")
    end
    if selected == 1 then
        change_root(item.path)
    elseif not item.dir then
        if not enter_folder then editor:open(item.path, tree.move_focus_to_file) end
    elseif enter_folder then
        change_root(item.path)
    else
        expanded[item.path] = not expanded[item.path]
        if expanded[item.path] then children = {} end
        rebuild(item.path)
        draw()
    end
end

local function delete()
    local item = items[selected]
    if item.dir then return editor:display_error("Folders cannot be deleted") end
    local ok, deleted = pcall(editor.delete_file, editor, item.path)
    if not ok then return editor:display_error(tostring(deleted):match("^[^\n]+")) end
    if not deleted then return end
    selected, children = selected - 1, {}
    rebuild()
    draw()
    editor:display_info("File deleted")
end

-- Always resolve from the original selection, even after several ../ steps.
local function destination(value)
    if path_sep == "\\" then value = value:gsub("/", "\\") end
    if value:sub(1, 1) == path_sep or (path_sep == "\\" and value:match("^%a:")) then
        return value
    end
    local base = editing.base
    return base .. (base:sub(-1) == path_sep and "" or path_sep) .. value
end

-- Only rebuild when a directory component changes. Temporarily show a
-- different root if the destination lies outside the current project.
local function preview(value)
    if not editing then return end
    local prefix = destination(value):match("^(.*" .. path_sep .. ")")
    if prefix == editing.prefix then return end
    editing.prefix = prefix
    -- Keep a new folder's name under its nearest existing parent.
    while prefix and not editor:is_directory(prefix) do
        prefix = editor:parent_path(prefix)
    end
    if not prefix then return end
    local folder = editor:absolute_path(prefix)
    if folder == editing.folder then return end
    editing.folder = folder
    expanded = {}
    for path, open in pairs(editing.expanded) do expanded[path] = open end
    local parent = folder
    while parent do
        expanded[parent] = true
        if parent == editor.project_root then break end
        parent = editor:parent_path(parent)
    end
    editing.root = parent or folder
    rebuild()
    draw()
end

local function edit(action)
    local item = items[selected]
    if selected == 1 and action ~= "new" then return end
    if action == "copy" and item.dir then return editor:display_error("Not a file") end
    if not item.path then return end
    if action == "copy" and editor:has_unsaved_changes(item.path) then
        local answer = editor:prompt("Unsaved edits will be excluded. Copy disk version? [y/N]", true)
        answer = answer and answer:lower():match("^%s*(.-)%s*$")
        if answer ~= "y" and answer ~= "yes" then return end
    end
    local base = action == "new" and item.dir and item.path or editor:parent_path(item.path)
    if not base then return end
    -- Let the input receive ordinary letters, including n, m, c and d.
    for key in pairs(shortcuts) do ui:on_key(key, nil) end
    input:set_value("")
    input:set_style {placeholder = action == "new" and "New name" or action .. " " .. item.name .. " to"}
    editing = {action = action, item = item, base = base,
               expanded = expanded, offset = offset, selected = selected}
    preview("")
    ui:focus(input)
end

local function finish(path)
    local saved = editing
    editing = nil
    ui:focus(nil)
    ui:on_key(shortcuts)
    selected, offset = saved.selected, saved.offset
    if path then
        -- Fall back to the root when the destination is hidden or outside the tree.
        children, selected = {}, 2
        if saved.action == "move" then expanded[path] = expanded[saved.item.path] end
    else
        expanded = saved.expanded
    end
    rebuild(path)
    draw()
end

local function submit()
    local value = input:value()
    if value == "" then return end
    local action, item = editing.action, editing.item
    local path = destination(value)
    local directory = path:sub(-1) == path_sep
    -- A trailing slash creates a folder or keeps the original filename.
    -- Errors leave the field active so the user can correct the path.
    if directory and action ~= "new" then path = path .. item.name end
    local ok, message = pcall(function()
        if action == "new" then
            if directory and editor:is_directory(path) then return "Folder already exists" end
            editor:create_path(path)
            if directory then
                editing.prefix = nil
                preview(value)
            end
            return directory and "Folder created" or "File created"
        elseif action == "copy" then
            editor:copy_file(item.path, path)
            return "File copied"
        end
        editor:move_path(item.path, path)
        return item.dir and "Folder moved" or "File moved"
    end)
    if not ok then return editor:display_error(tostring(message):match("^[^\n]+")) end
    editor:display_info(message)
    finish(editor:absolute_path(path))
end

function tree.open()
    assert(math.type(tree.indent) == "integer" and tree.indent >= 0, "file_tree.indent must be a nonnegative integer")
    local existing = editor.ui:get(split_id)
    if existing then existing:close() end
    -- A scratch document starts with the working directory as its root.
    -- Keep that root when the first file opens in a nested directory.
    editor.project_root = editor.project_root
    rows, children, expanded = {}, {}, {[editor.project_root] = true}
    selected, offset, editing = 2, 0, nil
    rebuild()
    ui = editor.ui:open {
        id = split_id, open_to = tree.side, size = tree.size,
        min_width = tree.min_width, min_height = tree.min_height,
        bg = tree.theme.bg, close_on_empty = true,
    }
    ui:on_resize(draw)
    input = ui:input {bg = tree.theme.selection_bg, fg = tree.theme.selection_fg}
    input:on("change", preview)
    input:on_key {enter = submit, esc = function() finish(nil) end}
    shortcuts = {
        up = function() selected = selected - 1; draw() end,
        down = function() selected = selected + 1; draw() end,
        ctrl_up = function() selected = 1; draw() end,
        ctrl_down = function() selected = #items; draw() end,
        [keys.open] = function() activate(false) end,
        [keys.change_root] = function() activate(true) end,
        [keys.new] = function() edit("new") end,
        [keys.delete] = delete,
        [keys.copy] = function() edit("copy") end,
        [keys.move] = function() edit("move") end,
        [keys.toggle] = tree.toggle,
        ctrl_o = function() editor:open() end,
        ctrl_shift_f = function() editor:project_search() end,
    }
    ui:on_key(shortcuts)
    draw()
end

function tree.toggle()
    local existing = editor.ui:get(split_id)
    if existing then existing:close() else tree.open() end
end

-- A legacy config may already bind this key to editor:toggle_file_tree().
if not global_event_mapping[keys.toggle] then event_mapping[keys.toggle] = tree.toggle end
if tree.open_on_project then event_mapping["project_open"] = tree.open end
