--[[
Bracket Pairs v0.9

Automatically insert and delete brackets and quotes where appropriate
Also helps when you want to pad out brackets and quotes with whitespace
]]--

autopairs = {}

local has_word_check, word_check = pcall(function() return editor.is_word_character end)

local function is_word_character(ch)
    if has_word_check and word_check then
        return word_check(editor, ch)
    end
    return ch:match("[%w_]") ~= nil
end

-- The following pairs are in the form [start of pair][end of pair]
autopairs.pairings = {
    -- Bracket pairs
    "()", "[]", "{}",
    -- Quote pairs
    '""', "''", "``",
}

-- Determine whether we are currently inside a pair
function autopairs:in_pair()
    if editor.cursor == nil then return false end
    local cursor, selection = editor.cursor, editor.selection
    if selection and (cursor.x ~= selection.x or cursor.y ~= selection.y) then return false end
    -- Get first candidate for a pair
    local first
    if editor.cursor.x == 0 then
        first = ""
    else
        first = editor:get_character_at(editor.cursor.x - 1, editor.cursor.y)
    end
    -- Get second candidate for a pair
    local second = editor:get_character_at(editor.cursor.x, editor.cursor.y)
    -- See if there are any matches
    local potential_pair = first .. second
    for _, v in ipairs(autopairs.pairings) do
        if v == potential_pair then
            return true
        end
    end
    return false
end

-- Automatically delete end pair if user deletes corresponding start pair
local pair_before_backspace, padding
event_mapping["*"] = function() padding = nil end
event_mapping["before:backspace"] = function()
    local cursor = editor.cursor
    local padded = padding and cursor and cursor.x == padding.x and cursor.y == padding.y
        and editor:get_line() == padding.line and editor.selection.x == cursor.x and editor.selection.y == cursor.y
    pair_before_backspace = (padded or autopairs:in_pair()) and cursor or nil
end
event_mapping["backspace"] = function()
    local previous, cursor = pair_before_backspace, editor.cursor
    pair_before_backspace = nil
    if previous and cursor and cursor.y == previous.y and cursor.x + 1 == previous.x then
        editor:remove_at(editor.cursor.x, editor.cursor.y)
    end
end

-- Automatically insert an extra space if the user presses space between pairs
local pair_before_space
event_mapping["before:space"] = function()
    pair_before_space = autopairs:in_pair() and editor.cursor or nil
end
event_mapping["space"] = function()
    local previous, cursor = pair_before_space, editor.cursor
    pair_before_space = nil
    if previous and cursor and cursor.y == previous.y and cursor.x == previous.x + 1 then
        editor:insert(" ")
        editor:move_left()
        padding = {x = editor.cursor.x, y = editor.cursor.y, line = editor:get_line()}
    end
end

-- Link up pairs to event mapping
for i, str in ipairs(autopairs.pairings) do
    local start_pair = string.sub(str, 1, 1)
    local end_pair = string.sub(str, 2, 2)
    -- Determine which implementation to use
    if start_pair == end_pair then
        -- Handle hybrid start_pair and end_pair
        event_mapping[start_pair] = function()
            if editor.cursor == nil then return end
            local x, y = editor.cursor.x, editor.cursor.y
            if x == 0 or editor:get_character_at(x - 1, y) ~= start_pair then return end
            local previous = x - 2
            -- An odd number of backslashes means this pair item was escaped.
            while previous >= 0 and editor:get_character_at(previous, y) == "\\" do
                previous = previous - 1
            end
            if (x - 2 - previous) % 2 == 1 then return end
            if editor:get_character_at(x, y) == end_pair then
                -- The user typed an existing closer. Keep the cursor past it.
                editor:remove_at(x, y)
            elseif start_pair ~= "'" or x < 2 or not is_word_character(editor:get_character_at(x - 2, y)) then
                editor:insert(end_pair)
                editor:move_left()
            end
        end
    else
        -- Handle traditional pairs
        event_mapping[end_pair] = function()
            if editor.cursor == nil then return end
            local x, y = editor.cursor.x, editor.cursor.y
            if x > 0 and editor:get_character_at(x - 1, y) == end_pair
                and editor:get_character_at(x, y) == end_pair then
                -- The user typed an existing closer. Keep the cursor past it.
                editor:remove_at(x, y)
            end
        end
        event_mapping[start_pair] = function()
            if editor.cursor == nil then return end
            local x, y = editor.cursor.x, editor.cursor.y
            if x == 0 or editor:get_character_at(x - 1, y) ~= start_pair then return end
            editor:insert(end_pair)
            editor:move_left()
        end
    end
end
