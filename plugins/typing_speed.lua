--[[
Typing Speed v0.3

Lets you know of your typing speed as you type
--]]

-- Program state
typing_speed = {
    time_between_words = {},
    last_capture = os.time(),
}

event_mapping["space"] = function()
    if #typing_speed.time_between_words >= 10 then
        typing_speed:pop()
    end
    local current = os.time()
    local elapsed = current - typing_speed.last_capture
    typing_speed.last_capture = current
    typing_speed:push(elapsed)
end

function typing_speed:push(value)
    table.insert(self.time_between_words, value)
end

function typing_speed:pop()
    return table.remove(self.time_between_words, 1)
end

function typing_speed_show()
    -- Work out the average seconds taken to type each word
    local sum = 0
    local count = #typing_speed.time_between_words
    for i = 1, count do
        sum = sum + typing_speed.time_between_words[i]
    end
    -- Count a burst within one clock tick over a one-second window.
    local wpm = 60 * count / math.max(1, sum)
    return tostring(math.floor(wpm + 0.5)) .. " wpm"
end
