--[[
Quickcomment v0.5

A plug-in to help you comment and uncomment lines quickly
]]--

quickcomment = {}

local line_comments = {
    Ada = "--", AppleScript = "--", Assembly = ";", AutoHotkey = ";",
    Awk = "#", Batch = "REM", Clojure = ";", CMake = "#", CoffeeScript = "#",
    ["Common Lisp"] = ";", Crystal = "#", Cython = "#", Dockerfile = "#",
    dotenv = "#", Elixir = "#", Elm = "--", ["Emacs Lisp"] = ";", Erlang = "%",
    Fish = "#", FORTRAN = "!", GDScript = "#", Gnuplot = "#", GraphQL = "#",
    Haskell = "--", INI = ";", ["INI file"] = ";", jq = "#", Lisp = ";", LLVM = ";",
    Lua = "--", Makefile = "#", Matlab = "%", Meson = "#", Nim = "#", Nix = "#",
    Nushell = "#", Perl = "#", PowerShell = "#", Prolog = "%", Python = "#",
    R = "#", Racket = ";", Raku = "#", Rego = "#", Ruby = "#", Shell = "#",
    SQL = "--", TOML = "#", Vim = '"', VHDL = "--", Wat = ";;",
    ["WebAssembly Text"] = ";;", Yaml = "#", Zsh = "#",
}

local block_comments = {
    CSS = {"/*", "*/"}, HTML = {"<!--", "-->"},
    Markdown = {"<!--", "-->"}, XML = {"<!--", "-->"},
    Handlebars = {"{{!--", "--}}"}, ERB = {"<%#", "%>"},
    OCaml = {"(*", "*)"}, Pascal = {"{", "}"},
}

function quickcomment:comment_start()
    local kind = editor.document_type
    local pair = block_comments[kind]
    if pair then return pair[1], pair[2] end
    return line_comments[kind] or "//"
end

function quickcomment:comment(y)
    local line = editor:get_line_at(y)
    local indent, body = line:match("^([ \t]*)(.*)$")
    local opening, closing = self:comment_start()
    if closing and body:find(closing, 1, true) then
        return editor:display_error("QuickComment: the line contains a comment terminator")
    end

    local old_x = editor.cursor.x
    if closing then
        editor:insert_at(" " .. closing, utf8.len(line), y)
    end
    editor:insert_at(opening .. " ", #indent, y)
    if old_x >= #indent then old_x = old_x + utf8.len(opening) + 1 end
    editor:move_to(old_x, y)
end

function quickcomment:uncomment(y)
    if not self:is_commented(y) then return end
    local line = editor:get_line_at(y)
    local indent, body = line:match("^([ \t]*)(.*)$")
    local opening, closing = self:comment_start()
    local old_x = editor.cursor.x
    local prefix = opening
    if body:sub(#opening + 1, #opening + 1) == " " then prefix = prefix .. " " end
    if closing then
        local trimmed = body:gsub("[ \t]+$", "")
        local trailing = #body - #trimmed
        local content = trimmed:sub(#prefix + 1, -#closing - 1)
        if content:sub(-1) == " " then closing = " " .. closing end
        local x = utf8.len(line) - trailing - utf8.len(closing)
        for _ = 1, utf8.len(closing) do editor:remove_at(x, y) end
    end
    for _ = 1, utf8.len(prefix) do editor:remove_at(#indent, y) end
    if old_x >= #indent then old_x = math.max(#indent, old_x - utf8.len(prefix)) end
    editor:move_to(old_x, y)
end

function quickcomment:is_commented(y)
    local opening, closing = self:comment_start()
    local body = editor:get_line_at(y):match("^[ \t]*(.*)$")
    if body:sub(1, #opening) ~= opening then return false end
    if closing then body = body:gsub("[ \t]+$", "") end
    return not closing or (#body >= #opening + #closing and body:sub(-#closing) == closing)
end

function quickcomment:toggle_comment(y)
    if self:is_commented(y) then
        self:uncomment(y)
    else
        self:comment(y)
    end
end

event_mapping["alt_c"] = function()
    local cursor = editor.cursor
    local select = editor.selection
    if not cursor or not select then return end
    editor:commit()
    local no_select = select.x == cursor.x and select.y == cursor.y
    if no_select then
        quickcomment:toggle_comment(editor.cursor.y)
    else
        -- toggle comments on a group of lines
        if cursor.y > select.y then
            for line = select.y, cursor.y do
                editor:move_to(0, line)
                quickcomment:toggle_comment(editor.cursor.y)
            end
        else
            for line = cursor.y, select.y do
                editor:move_to(0, line)
                quickcomment:toggle_comment(editor.cursor.y)
            end
        end
        editor:move_to(cursor.x, cursor.y)
        editor:select_to(select.x, select.y)
    end
    -- Avoid weird behaviour with cursor moving up and down
    editor:cursor_snap()
    editor:commit()
end
