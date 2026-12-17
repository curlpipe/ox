-- Ox Setup. Embedded at startup only, in a private editor session.
-- All choices live here until the user explicitly selects Write.
local session, original = ...
session.quit = false

-- The manager still validates and installs the response. Yield only while
-- waiting for the network, so setup can repaint and process Esc or resize.
function http.get(url)
    local poll = session.fetch(url)
    while true do
        local response = poll()
        if response then return response end
        coroutine.yield()
    end
end
local path = editor.config_path
-- Keep the default flag separate from the user's current selection.
-- The last two columns are short labels for narrow terminals.
local plugins = {
    {"autoindent",          "Indents new lines automatically", "Autoindent", "Indents new lines"},
    {"pairs",               "Closes brackets and quotes",      "Pairs",      "Closes brackets"},
    {"quickcomment",        "Comments or uncomments lines",    "Comment",    "Toggles comments"},
    {"emmet",               "Expands shortcuts into HTML",     "Emmet",      "Expands HTML tags"},
    {"live_html",           "Previews HTML as you edit",       "Live HTML",  "Previews HTML"},
    {"discord_rpc",         "Shows Ox activity on Discord",    "Discord",    "Shares Ox activity"},
    {"git",                 "Shows diffs and commits changes",     "Git",        "Diff, commit, push"},
    {"pomodoro",            "Times work sessions and breaks",  "Pomodoro",   "Times work and rest"},
    {"todo",                "Checks off tasks in .todo files", "Todo",       "Checks off tasks"},
    {"typing_speed",        "Displays your typing speed",     "Speed",      "Shows typing speed"},
    {"update_notification", "Alerts you to new Ox releases",   "Updates",    "Checks for updates"},
}
local defaults = {autoindent=true, pairs=true, quickcomment=true}
local enabled = {}
for key in pairs(defaults) do enabled[key] = true end
local settings = {
    theme="default", indent="tabs", width=4, numbers=true, left=1, right=1,
    tabs=true, separators=true, greeting=true, mouse=true, scroll=4, wrap=true,
    icons=false, tree=false, languages=true,
}

-- Keep the generated file independent of the setup session and its globals.
local function configuration()
    local lines = {"-- Configuration generated for Ox " .. editor.version .. " by the configuration assistant"}
    local function line(text) lines[#lines+1] = text end
    local function option(key, value)
        line(key .. " = " .. string.format("%q", value))
    end

    if settings.theme ~= "default" then line(session.themes[settings.theme]) end
    line("\n-- Document and navigation")
    option("document.indentation", settings.indent)
    option("document.tab_width", settings.width)
    option("document.wrap_cursor", settings.wrap)
    option("terminal.mouse_enabled", settings.mouse)
    option("terminal.scroll_amount", settings.scroll)
    line("\n-- Editor layout")
    option("line_numbers.enabled", settings.numbers)
    option("line_numbers.padding_left", settings.left)
    option("line_numbers.padding_right", settings.right)
    option("tab_line.enabled", settings.tabs)
    option("tab_line.separators", settings.separators)
    option("greeting_message.enabled", settings.greeting)
    option("file_tree.icons", settings.icons and settings.tree)
    option("file_tree.language_icons", settings.languages)

    -- Status and tab placeholders are expanded by the usual Ox renderers.
    local icon = settings.icons and "{icon} " or ""
    if settings.icons or enabled.git then
        option("tab_line.format", "  " .. icon .. "{file_name}{modified}" ..
            (enabled.git and " {git_status}" or "") .. "  ")
    end
    if settings.icons or enabled.git or enabled.typing_speed or enabled.pomodoro then
        local left = "  {file_name}{modified}  |  " .. icon .. "{file_type}  |"
        local right = "|  {cursor_y} / {line_count}  {cursor_x}  "
        if enabled.pomodoro then left = left .. "  {pomodoro_show}  |" end
        if enabled.git then right = "|  {git_branch}  " .. right end
        if enabled.typing_speed then right = "|  {typing_speed_show}  " .. right end
        line(("status_line.parts = {%q, %q}"):format(left, right))
    end
    line("\n-- Plugins")
    for _, plugin in ipairs(plugins) do
        if enabled[plugin[1]] then line(('load_plugin("%s.lua")'):format(plugin[1])) end
    end
    if enabled.git and settings.icons then line("git = { icons = true }") end
    return table.concat(lines, "\n") .. "\n"
end

local function read(name)
    local f, err, code = io.open(name, "rb")
    if not f and code == 2 then return nil end
    assert(f, err)
    local data, message = f:read("a")
    f:close()
    return assert(data, message)
end

local function save(job)
    local data = configuration()
    assert(load(data, path, "t"))
    assert(read(path) == original, "Configuration changed on disk. Restart setup.")
    -- Use the same built-in detection and downloader as the plugin manager.
    -- A failed download leaves the current config in place so it can be retried.
    for _, plugin in ipairs(plugins) do
        local name = plugin[1]
        if enabled[name] and not plugin_manager:plugin_downloaded(name) then
            job.queue[#job.queue+1] = name
        end
    end
    -- One five-second window for the whole batch, including network time.
    -- Yield between frames so Esc and resize work until the write begins.
    local deadline = session.now() + 5
    for i, name in ipairs(job.queue) do
        job.caption = ("Downloading %d of %d"):format(i, #job.queue)
        job.detail = name .. ".lua"
        coroutine.yield() -- Show the plugin name before starting its request.
        local err = plugin_manager:download_plugin(name)
        if err then error(name .. ": " .. err, 0) end
    end

    -- Built-in and previously installed plugins need no network request.
    -- Keep the same progress screen without reporting a fictitious download.
    job.caption = #job.queue > 0 and "Downloads complete" or "Preparing configuration"
    job.detail = "Ready to save your settings."
    while session.now() < deadline do coroutine.yield() end

    -- Downloading may have taken a while. Never replace a concurrent edit.
    assert(read(path) == original, "Configuration changed on disk. Restart setup.")
    local tmp = path .. ".new"
    assert(not read(tmp), "Check existing temporary file " .. tmp)
    local file = assert(io.open(tmp, "wb"))
    local ok, err = file:write(data)
    local closed, close_err = file:close()
    if not ok or not closed then os.remove(tmp); error(err or close_err) end

    -- Keep earlier backups. Move the old file only after the new one is complete.
    local backup
    if original then
        backup = path .. "-backup"
        local n = 1
        while file_exists(backup) do
            n = n + 1
            backup = path .. "-backup-" .. n
        end
        local moved, message = os.rename(path, backup)
        if not moved then os.remove(tmp); error(message) end
    end
    local moved, message = os.rename(tmp, path)
    if not moved then
        if backup then assert(os.rename(backup, path)) end
        os.remove(tmp)
        error(message)
    end
    return backup, data
end

-- Stages are rebuilt from the saved choices, so Back and resize preserve edits.
local stages = {"Welcome", "Theme", "Indent", "Numbers", "Tabs", "Greeting", "Mouse",
                "Icons", "File tree", "Plugins", "Review", "Finish"}
local page, ui, build, download = 1
local preview, scroll, backup = false, 1, nil
local function available(i)
    return stages[i] ~= "File tree" or settings.icons
end
local function exit()
    session.tick, download = nil, nil
    session.quit = true
    ui:close()
end

-- Enter a stage at the edge nearest the one we just left.
local field = 1
local function go(delta)
    if page == #stages or page + delta < 1 then ui:close(); return end
    field = delta > 0 and 1 or nil
    repeat page = page + delta until available(page)
    build()
end

local function cycle(values, value, delta)
    for i, v in ipairs(values) do
        if v == value then return values[(i - 1 + delta) % #values + 1] end
    end
end

-- A theme can override only a few colours. Reset both editor and syntax first.
local function apply(name)
    session.reset_theme()
    assert(load(session.themes[name], name, "t"))()
end

local function sample()
    if editor.document_count > 0 then return end
    editor:new()
    editor:insert([[-- A small Lua program
local function greet(name)
    return "Hello, " .. name
end

for i = 1, 3 do
    print(greet("Ox"), i)
end
]])
    editor:move_to(0, 1)
    editor:set_file_type("Lua")
    editor:set_read_only(true)
    -- A scratch buffer has no disk name. Keep the preview free of file icons.
    tab_line.format = "  preview.lua  "
    status_line.parts = {"  preview.lua | {file_type}", "{cursor_y} / {line_count}  "}
end

-- Stick to the terminal's standard sixteen colours. The pointer and
-- checkbox remain visible even when a terminal suppresses colour entirely.
local setup_theme = {
    fg="white", bg="black",
    text={focus_fg="white", focus_bg="darkblue"},
}
local function title(text)
    return ui:text {text=" " .. text, fg="white", bg="darkblue", height=1}
end

-- Bind each advertised action once for the keyboard and both click targets.
-- Hints without a callback describe keys handled by a field or by Ox.
local function shortcuts(actions)
    local parts = {}
    for _, action in ipairs(actions) do
        local key, caption, callback = table.unpack(action)
        local hotkey = ui:text {text=" [" .. key .. "]", fg="cyan"}
        local label = ui:text {text=" " .. caption .. " ", fg="grey"}
        if callback then
            ui:on_key(key:lower(), callback)
            hotkey:on("click", callback)
            label:on("click", callback)
        end
        parts[#parts+1] = hotkey
        parts[#parts+1] = label
    end
    return ui:container {height=1, direction="horizontal", table.unpack(parts)}
end

local function sidebar()
    local rows = {ui:text {text=" OX SETUP", fg="black", bg="grey"}}
    for i, name in ipairs(stages) do
        if available(i) then
            local prefix = i == page and " > " or i < page and " + " or "   "
            local label = prefix .. name
            rows[#rows+1] = i == page and title(label) or ui:text {text=" " .. label, fg="white", bg="darkgrey"}
        end
    end
    return ui:container {width=16, bg="darkgrey", table.unpack(rows)}
end

-- A real Ox document occupies the rest of the screen on this stage.
-- Its tab, status line, gutter and syntax all use the selected theme.
local function theme_page()
    sample()
    apply(settings.theme)
    ui:close()
    ui = editor.ui:open {
        id="setup.themes", open_to="left", size=0.42, min_width=24, min_height=18,
        theme=setup_theme,
    }
    local name = ui:text {text=" " .. settings.theme, height=1}
    local function step(delta)
        settings.theme = cycle(session.theme_names, settings.theme, delta)
        apply(settings.theme)
        name:set_text(" " .. settings.theme)
    end
    local function left() step(-1) end
    local function right() step(1) end
    local function back() go(-1) end
    local function next_page() go(1) end
    ui:container {
        sidebar(), title("Choose a theme"), name,
        shortcuts {{"Left","Previous",left}},
        shortcuts {{"Right","Next theme",right}},
        shortcuts {{"Up","Back",back}, {"Down","Next",next_page}},
    }
    ui:on_key {esc=exit, enter=next_page}
end

local function summary()
    local names = {}
    for _, plugin in ipairs(plugins) do
        if enabled[plugin[1]] then names[#names+1] = plugin[1] end
    end
    return "Theme: " .. settings.theme .. "\nIndent: " .. settings.indent .. " (" .. settings.width .. ")\n" ..
        "Plugins: " .. (#names > 0 and table.concat(names, ", ") or "none")
end

-- Start once after the file is committed. Resizing only redraws the results.
local checks = {offset=1}
local function poll_checks()
    local result = checks.poll()
    if result then
        checks.warnings, checks.poll, session.tick = result, nil, nil
        build()
    end
end

local function diagnosis(add, height)
    if checks.poll then
        add(ui:text {text="Checking for warnings...", height=height})
        return
    end

    -- Page through rendered rows so even a long path fits a narrow terminal.
    local warnings = checks.warnings
    local text = #warnings == 0 and "No local warnings." or "- " .. table.concat(warnings, "\n- ")
    local rows = session.wrap_rows(text, ui:width() - 19)
    local count = height - 1
    local last = math.max(1, #rows - count + 1)
    checks.offset = math.min(checks.offset, last)
    local heading = "Warnings (" .. #warnings .. ")"
    if last > 1 then
        local function scroll_by(delta)
            checks.offset = math.max(1, math.min(last, checks.offset + delta))
            build()
        end
        ui:on_key {pageup=function() scroll_by(-count) end, pagedown=function() scroll_by(count) end}
        heading = heading .. "  [PgUp/PgDn] Scroll"
    end
    add(title(heading))
    add(ui:text {text=table.concat(rows, "\n", checks.offset, math.min(#rows, checks.offset+count-1)), height=count})
end

-- Animate a group of green blocks while a request is pending. The count
-- tracks files rather than pretending we know the size of the response.
local function animate(job)
    local position = job.frame % 14
    for i, block in ipairs(job.blocks) do
        local lit = i <= position + 1 and i > position - 3
        block:set_style {bg=lit and "green" or "white"}
        block:set_text(lit and "##" or "  ")
    end
    job.frame = job.frame + 1
end

local function progress(add, job)
    local blocks = {}
    for i = 1, 11 do
        -- Match glyph and fill colours for solid blocks. A colourless TTY sees ##.
        blocks[i] = ui:text {width=2, fg="green", bg="white"}
    end
    job.blocks = blocks
    animate(job)
    local bar = ui:container {direction="horizontal", gap=1, width=34, height=1, bg="white",
        ui:text {width=1, bg="white"}, table.unpack(blocks)}
    add(ui:text(job.caption))
    add(ui:text(job.detail))
    add(bar)
end

-- Row helpers keep the pages below declarative. Highlight comes from focus.
local function pages()
    local items, controls = {}, {}
    local function add(widget)
        items[#items+1] = widget
        return widget
    end
    local example, render_example
    local function demonstrate(render)
        example = add(ui:text {text=render(), border="ascii"})
        render_example = render
    end
    local function option(render, change, checkbox)
        local row = add(ui:text {focusable=true, height=1})
        local function update(delta)
            if delta then
                change(delta)
                if example then example:set_text(render_example()) end
            end
            local text = render()
            row:set_text(" " .. text)
            row:set_style {focus_text=">" .. text}
        end
        local function next_value() update(1) end
        local function previous() update(-1) end
        if checkbox then
            row:on_key {space=next_value, enter=next_value}
            row:on("click", next_value)
        else
            row:on_key {left=previous, right=next_value}
            row:on {click=next_value, right_click=previous}
        end
        update()
        local index = #controls + 1
        controls[index] = row
        row:on("focus", function() field = index end)
    end
    local function toggle(key, label)
        option(function() return " " .. label .. (settings[key] and "   [x]" or "   [ ]") end,
            function() settings[key] = not settings[key] end, true)
    end
    local function selector(key, label, change)
        option(function() return " " .. label .. "   < " .. settings[key] .. " >" end, change)
    end
    local function number(key, label, minimum, maximum)
        selector(key, label, function(delta)
            settings[key] = math.max(minimum, math.min(maximum, settings[key] + delta))
        end)
    end
    local function choice(key, label, values)
        selector(key, label, function(delta)
            settings[key] = cycle(values, settings[key], delta)
        end)
    end
    local function note(text)
        return add(ui:text {text=text, overflow="wrap"})
    end

    local stage = stages[page]
    if preview then
        local lines = {}
        for line in configuration():gmatch("([^\n]*)\n") do lines[#lines+1] = line end
        local height = ui:height() - 6
        scroll = math.max(1, math.min(scroll, #lines-height+1))
        note("Your generated configuration file")
        add(ui:text {text=table.concat(lines,"\n",scroll,math.min(#lines,scroll+height-1)),height=height})
    elseif stage == "Welcome" then
        if not original then
            note("Thank you for installing Ox!\nWe noticed you don't have a configuration file.\n")
        end
        note("Welcome to the configuration assistant for the Ox Editor.\n")
        note("This set-up process will help you customise and configure Ox. It takes about 3 minutes.")
        note("\nYou can always return using ox --config-assist.")
        note("\nDo you wish to set up the editor?")
    elseif stage == "Indent" then
        note("Great choice, now let's move on to indentation.\n")
        choice("indent","Indentation",{"tabs","spaces"})
        number("width","Columns per indent",1,32)
        demonstrate(function()
            return "if ready then\n" .. (" "):rep(settings.width) .. "run()\nend"
        end)
        note("\nTabs keep a single tab character. Spaces insert the selected number of spaces.")
    elseif stage == "Numbers" then
        note("Great, now for deciding which parts of the editor should be visible.\n")
        toggle("numbers","Show line numbers")
        number("left","Padding on the left",0,12)
        number("right","Padding on the right",0,12)
        demonstrate(function()
            local function gutter(n)
                if not settings.numbers then return "" end
                return (" "):rep(settings.left) .. n .. (" "):rep(settings.right) .. "| "
            end
            return gutter(1) .. "local x = 1\n" .. gutter(2) .. "print(x)"
        end)
        note("\nPadding counts blank columns on each side of a line number.")
    elseif stage == "Tabs" then
        note("Would you like the tab line to be visible?\n")
        toggle("tabs","Show the tab line")
        toggle("separators","Separate tabs with |")
        demonstrate(function()
            if not settings.tabs then return "Tab line hidden" end
            return " main.lua " .. (settings.separators and "|" or " ") .. " readme.md "
        end)
    elseif stage == "Greeting" then
        note("Would you like the greeting message to be visible on start-up?\n")
        toggle("greeting","Show the greeting")
        note("\nThe greeting appears when you open Ox without a file.")
    elseif stage == "Mouse" then
        note("Now for the mouse and cursor behaviour.\n")
        toggle("mouse","Enable mouse input")
        number("scroll","Scroll sensitivity",1,7)
        toggle("wrap","Wrap cursor at line ends")
        note("\nScroll sensitivity ranges from 1 (least sensitive) to 7 (most sensitive).")
        note("\nCursor wrapping moves the cursor onto the next line at the edge of a line.")
    elseif stage == "Icons" then
        note("Would you like to enable icons in the tab and status lines?\n")
        toggle("icons","Enable icons")
        note("\nChoose a Nerd Font in your terminal for icon support. Leave this off for plain text.")
    elseif stage == "File tree" then
        note("Would you like icons in the file tree?\n")
        toggle("tree","Show file tree icons")
        toggle("languages","Use language icons")
    elseif stage == "Plugins" then
        -- At 58 columns we have 39 cells after the sidebar and padding.
        local compact = ui:width() < 79
        local format = compact and "%-10s | %s" or "%-19s | %s"
        add(ui:text {text="      " .. format:format("Plugin", "Description"), fg="black", bg="grey"})
        for _, plugin in ipairs(plugins) do
            local key = plugin[1]
            local name = compact and plugin[3] or key
            local description = compact and plugin[4] or plugin[2]
            local columns = format:format(name, description)
            local suffix = (defaults[key] and "* " or "  ") .. columns
            option(function() return (enabled[key] and "[x]" or "[ ]") .. suffix end,
                function() enabled[key] = not enabled[key] end, true)
        end
        note("* Enabled by default")
        note("Missing plugins download on Write.")
    elseif stage == "Review" then
        note("Set-up is complete!")
        -- Keep the selected options visible while Write runs in this same stage.
        note(summary() .. "\n")
        if download then
            progress(add, download)
        else
            note("Write this configuration to")
            add(ui:text {text=path, height=1})
            if original then note("The existing file will be backed up.") end
        end
    else
        local message = "Configuration file was successfully generated.\n"
        local footer = "Just a few things before you go:\n" ..
            "Documentation: github.com/curlpipe/ox/wiki\n" ..
            "Report bugs or request features:\ngithub.com/curlpipe/ox/issues/new/choose\n" ..
            "I hope you enjoy your Ox experience!\nReady to start Ox?"
        note(message)
        if backup then add(ui:text {text="Backup: " .. backup, height=1}) end
        -- Reserve the title, padding, shortcuts and wrapped copy before paging warnings.
        local width = ui:width() - 19
        local rows = #session.wrap_rows(message, width) + #session.wrap_rows(footer, width)
        diagnosis(add, ui:height() - 4 - rows - (backup and 1 or 0))
        note(footer)
    end
    return items, controls
end

local function resume_save()
    local job = download
    local previous = job.caption
    local ok, result, saved = coroutine.resume(job.worker, job)
    if not ok then
        session.tick, download = nil, nil
        build()
        editor:display_error(tostring(result))
    elseif coroutine.status(job.worker) == "dead" then
        download, backup = nil, result
        checks.poll = session.diagnose(saved)
        session.tick = poll_checks
        go(1)
    elseif previous ~= job.caption then
        session.tick = resume_save
        build()
    elseif job.blocks then
        animate(job)
    end
end

local function write()
    download = {queue={}, frame=0, worker=coroutine.create(save)}
    resume_save()
end

-- Rebuild only when the structure changes. Ordinary edits update the
-- retained widgets in place, keeping focus on the current field.
build = function()
    if download then download.blocks = nil end
    if ui then ui:close() end
    apply("default16")
    ui = editor.ui:open {
        id="setup.main", open_to="full", min_width=1, min_height=1, theme=setup_theme,
    }
    ui:on_key("esc", exit)
    if ui:width() < 58 or ui:height() < 19 then
        ui:text {text="Ox Setup needs 58 x 20. Resize or press Esc to exit.", overflow="wrap"}
        return
    end
    if page == 2 then return theme_page() end

    local items, controls = pages()
    local function move(delta)
        scroll = scroll + delta
        build()
    end
    local function navigate(delta)
        local next_row = controls[(field or #controls) + delta]
        if next_row then ui:focus(next_row) else go(delta) end
    end
    local function back() navigate(-1) end
    local function advance() navigate(1) end
    local function inspect()
        preview, scroll = not preview, 1
        build()
    end

    -- Keep each page's advertised keys and bindings together. Review has
    -- no implicit accept action: only W or clicking Write starts a save.
    local function hints(actions)
        items[#items+1] = shortcuts(actions)
    end
    local stage = stages[page]
    if download then
        hints {{"Esc","Exit",exit}}
    elseif preview then
        ui:on_key {up=function() move(-1) end, down=function() move(1) end,
            p=inspect}
        hints {{"Up/Down","Scroll"}, {"Enter","Return",inspect}}
    elseif stage == "Review" then
        ui:on_key("p", inspect)
        hints {{"Enter","Preview",inspect}, {"W","Write",write}}
        hints {{"Up","Back",back}, {"Esc","Exit",exit}}
    elseif stage == "Finish" then
        hints {{"Enter","Start Ox",advance}, {"Esc","Exit",exit}}
    elseif stage == "Welcome" then
        ui:on_key("enter", advance)
        hints {{"Down","Begin",advance}, {"Esc","Exit",exit}}
    else
        if stage == "Indent" then
            hints {{"Tab","Field"}, {"Left/Right","Adjust"}}
        elseif stage == "Numbers" or stage == "Mouse" then
            hints {{"Tab","Field"}, {"Space","Toggle"}}
            hints {{"Left/Right","Adjust numbers"}}
        elseif #controls > 1 then
            hints {{"Tab","Field"}, {"Space","Toggle"}}
        else
            hints {{"Space","Toggle"}}
        end
        hints {{"Up","Back",back}, {"Down","Next",advance}}
    end

    local heading = preview and "Configuration" or stage
    local body = ui:container {padding=1, table.unpack(items)}
    local right = ui:container {title(heading), body}
    local divider = ui:text {width=1, fg="grey", text=("|\n"):rep(ui:height())}
    ui:container {direction="horizontal", sidebar(), divider, right}
    if #controls > 0 then ui:focus(controls[field or #controls]) end
end

build()
session.resize = build
