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
    return #indent, #opening + 1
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
    return #indent, -#prefix
end

function quickcomment:is_commented(y)
    local opening, closing = self:comment_start()
    local body = editor:get_line_at(y):match("^[ \t]*(.*)$")
    if opening == "REM" then
        return body:upper():match("^REM%f[%s%z]") ~= nil
    end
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
    local first, last = select, cursor
    if first.y > last.y then first, last = last, first end
    local start, finish = first.y, last.y
    if finish > start and last.x == 0 then finish = finish - 1 end
    finish = math.min(finish, editor.document_length)
    if start == 1 and editor:get_line_at(1):match("^#!") then start = 2 end
    if start > finish then return end

    -- Choose one action for the range and validate it before editing.
    local _, closing = quickcomment:comment_start()
    local uncomment = true
    for y = start, finish do
        if not quickcomment:is_commented(y) then
            uncomment = false
            if closing and editor:get_line_at(y):find(closing, 1, true) then
                return editor:display_error("QuickComment: the line contains a comment terminator")
            end
        end
    end
    editor:commit()
    for y = start, finish do
        if uncomment or not quickcomment:is_commented(y) then
            local change = uncomment and quickcomment.uncomment or quickcomment.comment
            local indent, delta = change(quickcomment, y)
            for _, point in ipairs({cursor, select}) do
                if point.y == y and point.x >= indent then
                    point.x = math.max(indent, point.x + delta)
                end
            end
        end
    end
    editor:move_to(select.x, select.y)
    editor:select_to(cursor.x, cursor.y)
    -- Avoid weird behaviour with cursor moving up and down
    editor:cursor_snap()
    editor:commit()
end
