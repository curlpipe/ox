--[[
Auto Indent v0.15

Helps you when programming by guessing where indentation should go
and then automatically applying these guesses as you program
]]--

autoindent = {}

-- Determine if a line starts with a certain string
function autoindent:starts(y, starting)
    if y < 1 then return nil end
    if starting:match("[%a_]$") then starting = starting .. "%f[^%w_]" end
    local line = editor:get_line_at(y)
    return line:match("^" .. starting)
end

-- Determine if a line ends with a certain string
function autoindent:ends(y, ending)
    if y < 1 then return nil end
    if ending:match("^[%a_]+$") then ending = "%f[%w_]" .. ending end
    local line = editor:get_line_at(y)
    return line:match(ending .. "[ \t]*$")
end

-- Determine if the line causes an indent when return is pressed on the end
function autoindent:causes_indent(y)
    if editor.document_type == "Python" then
        if y < 1 then return false end
        local line = editor:get_line_at(y)
        -- Mask quoted strings before removing a trailing comment.
        line = line:gsub("\\.", "_"):gsub('"[^"]*"', "_"):gsub("'[^']*'", "_"):gsub("#.*", "")
        return line:match("[:{%(%[]%s*$") ~= nil
    end
    -- Always indent on open brackets
    local is_bracket = self:ends(y, "%{") or self:ends(y, "%[") or self:ends(y, "%(")
    if is_bracket then return true end
    -- Language specific additions
    if editor.document_type == "Ruby" then
        if self:ends(y, "do") then return true end
    elseif editor.document_type == "Lua" then
        local func = self:ends(y, "%)") and (self:starts(y, "%s*function") or self:starts(y, "%s*local%s+function"))
        local func = func or self:ends(y, "function%([^)]*%)")
        if self:ends(y, "else") or self:ends(y, "do") or self:ends(y, "then") or func then return true end
    elseif editor.document_type == "Haskell" then
        if self:ends(y, "where") or self:ends(y, "let") or self:ends(y, "do") then return true end
    elseif editor.document_type == "Shell" then
        if self:ends(y, "then") or self:ends(y, "do") then return true end
    end
    return false
end

-- Determine if the line causes a dedent as soon as the pattern matches
function autoindent:causes_dedent(y)
    -- Always dedent after closing brackets
    local is_bracket = self:starts(y, "%s*%}") or self:starts(y, "%s*%]") or self:starts(y, "%s*%)")
    if is_bracket then return true end
    -- Check the line for token giveaways
	if editor.document_type == "Shell" then
        local end1 = self:starts(y, "%s*fi") or self:starts(y, "%s*done") or self:starts(y, "%s*esac")
        local end2 = self:starts(y, "%s*elif") or self:starts(y, "%s*else") or self:starts(y, "%s*;;")
        if end1 or end2 then return true end
	elseif editor.document_type == "Python" then
        local end1 = self:starts(y, "%s*else") or self:starts(y, "%s*elif")
        local end2 = self:starts(y, "%s*except") or self:starts(y, "%s*finally")
		if end1 or end2 then return true end
	elseif editor.document_type == "Ruby" then
        local end1 = self:starts(y, "%s*end") or self:starts(y, "%s*else") or self:starts(y, "%s*elseif")
        local end2 = self:starts(y, "%s*ensure") or self:starts(y, "%s*rescue") or self:starts(y, "%s*when")
		if end1 or end2 or self:starts(y, "%s*;;") then return true end
	elseif editor.document_type == "Lua" then
        local end1 = self:starts(y, "%s*end") or self:starts(y, "%s*else")
        local end2 = self:starts(y, "%s*elseif") or self:starts(y, "%s*until")
		if end1 or end2 then return true end
	elseif editor.document_type == "Haskell" then
		if self:starts(y, "%s*else") or self:starts(y, "%s*in") then return true end
    end
    return false
end

-- Set an indent at a certain y index
function autoindent:set_indent(y, new_indent)
    if y < 1 or not editor.cursor then return end
    local prefix = editor:get_line_at(y):match("^[ \t]*")
    local width = math.max(1, document.tab_width)
    -- Work out the indentation we want, and the indentation we have
    local target = math.max(0, math.floor(new_indent * width + 0.5))
    local current = math.floor(self:get_indent(y) * width + 0.5)
    -- Adjust the cursor by the number of characters inserted or removed before it.
    local x = editor.cursor.x
    if target > current then
        -- What we need is greater than what we have, insert indentation and move cursor
        local extra = target - current
        local tabs = prefix:sub(-1) == "\t" or (prefix == "" and document.indentation == "tabs")
        local addition = tabs and (("\t"):rep(extra // width) .. (" "):rep(extra % width))
            or (" "):rep(extra)
        editor:insert_at(addition, #prefix, y)
        if x >= #prefix then x = x + #addition end
    elseif target < current then
        -- What we need is less than what we have, remove indentation and move cursor
        local kept, columns = 0, 0
        for i = 1, #prefix do
            local next_column = columns + (prefix:sub(i, i) == "\t" and width or 1)
            if next_column > target then break end
            kept, columns = i, next_column
        end
        for _ = kept + 1, #prefix do editor:remove_at(kept, y) end
        local spaces = target - columns
        if spaces > 0 then editor:insert_at((" "):rep(spaces), kept, y) end
        if x >= #prefix then
            x = x - #prefix + kept + spaces
        else
            x = math.min(x, kept + spaces)
        end
    else
        -- Desired indentation already achieved!
        return
    end
    editor:move_to(x, y)
    editor:cursor_snap()
end

-- Get how indented a line is at a certain y index
function autoindent:get_indent(y)
    if y == nil then return nil end
    if y < 1 then return 0 end
    local prefix = editor:get_line_at(y):match("^[ \t]*")
    local _, tabs = prefix:gsub("\t", "")
    return tabs + (#prefix - tabs) / math.max(1, document.tab_width)
end

-- Utilties for when moving lines around
function autoindent:fix_indent()
    -- Check the indentation of the line above this one (and match the line the cursor is currently on)
    local indents_above = autoindent:get_indent(editor.cursor.y - 1)
    local indents_below = autoindent:get_indent(editor.cursor.y + 1)
    local new_indent = nil
    if editor.cursor.y == 1 then
        -- Always remove all indent when on the first line
        new_indent = 0
    elseif indents_below >= indents_above then
        new_indent = indents_below
    else
        new_indent = indents_above
    end
    -- Give a boost when entering an empty block
    local indenting_above = autoindent:causes_indent(editor.cursor.y - 1)
    local dedenting_below = autoindent:causes_dedent(editor.cursor.y + 1)
    if indenting_above and dedenting_below then
        new_indent = new_indent + 1
    end
    -- Set the indent
    autoindent:set_indent(editor.cursor.y, new_indent)
end

-- Handle the case where the enter key is pressed between two brackets
function autoindent:disperse_block()
    local indenting_above = autoindent:causes_indent(editor.cursor.y - 1)
    local opener = editor:get_line_at(editor.cursor.y - 1):match("(%S)[ \t]*$")
    local closer = editor:get_line_at(editor.cursor.y):match("^[ \t]*(%S)")
    local expected = opener and ({["{"] = "}", ["["] = "]", ["("] = ")"})[opener]
    local current_dedenting = expected and expected == closer
    if indenting_above and current_dedenting then
        local starting_indent = autoindent:get_indent(editor.cursor.y - 1)
        local old_cursor = editor.cursor
        editor:insert_line()
        autoindent:set_indent(editor.cursor.y, starting_indent)
        editor:move_to(old_cursor.x, old_cursor.y)
    end
end

event_mapping["enter"] = function()
    if editor.cursor ~= nil and editor.cursor.y > 1 then
        local cursor = editor.cursor
        -- Give the new line the same leading whitespace as the line before it.
        local prefix = editor:get_line_at(cursor.y - 1):match("^[ \t]*")
        if prefix ~= "" then
            editor:insert_at(prefix, 0, cursor.y)
            editor:move_to(cursor.x + #prefix, cursor.y)
        end
        -- Indent where appropriate
        if autoindent:causes_indent(editor.cursor.y - 1) then
            local new_level = autoindent:get_indent(editor.cursor.y) + 1
            autoindent:set_indent(editor.cursor.y, new_level)
        end
        -- Handle the case where enter is pressed, creating a multi-line block that requires neatening up
        autoindent:disperse_block()
    end
end

-- For each ascii characters and punctuation
local was_dedenting, dedented
for i = 32, 126 do
    local char = string.char(i)
    -- ... excluding the global event binding
    if char ~= "*" then
        -- Keep track of whether the line was previously dedenting beforehand
        event_mapping["before:" .. char] = function()
            if editor.cursor ~= nil then
                was_dedenting = autoindent:causes_dedent(editor.cursor.y)
            end
        end
        -- Trigger dedent checking
        event_mapping[char] = function()
            -- Dedent where appropriate
            if editor.cursor ~= nil then
                local y = editor.cursor.y
                local previous = dedented
                dedented = nil
                if autoindent:causes_dedent(y) and not was_dedenting then
                    local indent = autoindent:get_indent(y)
                    local prefix = editor:get_line():match("^[ \t]*")
                    autoindent:set_indent(y, indent - 1)
                    if indent > 0 and char:match("%a") then
                        local line = editor:get_line()
                        dedented = {y = y, line = line, removed = prefix:sub(#line:match("^[ \t]*") + 1)}
                    end
                elseif previous and previous.y == y and char:match("[%w_]")
                    and editor:get_line() == previous.line .. char then
                    -- A transient keyword prefix became an identifier.
                    local x = editor.cursor.x
                    editor:insert_at(previous.removed, #previous.line:match("^%s*"), y)
                    editor:move_to(x + #previous.removed, y)
                end
            end
        end
    end
end

function dedent_amount(y)
    local tabs = editor:get_line_at(y):match("^\t") ~= nil
    if tabs then
        return 1
    else
        return document.tab_width
    end
end

-- Shortcut to indent a selection
event_mapping["ctrl_tab"] = function()
    if editor.cursor ~= nil then
        local cursor = editor.cursor
        local select = editor.selection
        if cursor.y == select.y then
            -- Single line is selected
            local level = autoindent:get_indent(cursor.y)
            autoindent:set_indent(cursor.y, level + 1)
        else
            -- Multiple lines selected
            if cursor.y > select.y then
                for line = select.y, cursor.y do
                    editor:move_to(0, line)
                    local indent = autoindent:get_indent(line)
                    autoindent:set_indent(line, indent + 1)
                end
            else
                for line = cursor.y, select.y do
                    editor:move_to(0, line)
                    local indent = autoindent:get_indent(line)
                    autoindent:set_indent(line, indent + 1)
                end
            end
            local cursor_tabs = dedent_amount(cursor.y)
            local select_tabs = dedent_amount(select.y)
            editor:move_to(cursor.x + cursor_tabs, cursor.y)
            editor:select_to(select.x + select_tabs, select.y)
        end
        editor:cursor_snap()
    end
end

-- Shortcut to dedent a line
event_mapping["shift_tab"] = function()
    if editor.cursor ~= nil then
        local cursor = editor.cursor
        local select = editor.selection
        if cursor.x == select.x and cursor.y == select.y then
            -- Dedent a single line
            local level = autoindent:get_indent(editor.cursor.y)
            autoindent:set_indent(editor.cursor.y, level - 1)
        else
            -- Dedent a group of lines
            if cursor.y > select.y then
                for line = select.y, cursor.y do
                    editor:move_to(0, line)
                    local indent = autoindent:get_indent(line)
                    autoindent:set_indent(line, indent - 1)
                end
            else
                for line = cursor.y, select.y do
                    editor:move_to(0, line)
                    local indent = autoindent:get_indent(line)
                    autoindent:set_indent(line, indent - 1)
                end
            end
            local cursor_tabs = dedent_amount(cursor.y)
            local select_tabs = dedent_amount(select.y)
            editor:move_to(math.max(0, cursor.x - cursor_tabs), cursor.y)
            editor:select_to(math.max(0, select.x - select_tabs), select.y)
        end
        editor:cursor_snap()
    end
end
