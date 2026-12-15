-- Networking library (for plug-ins to use)
-- Uses curl

http = {
    backend = "curl",
}

function http.get(url)
    local options = http.bounded and "-q --fail --max-time 3 --max-filesize 1048576 " or ""
    return shell:output('curl ' .. options .. '-s -X GET "' .. url .. '"', true)
end

function http.post(url, data)
    return shell:output('curl -s -X POST -d "' .. data .. '" "' .. url .. '"', true)
end

function http.put(url, data)
    return shell:output('curl -s -X PUT -d "' .. data .. '"  "' .. url .. '"', true)
end

function http.delete(url)
    return shell:output('curl -s -X DELETE "' .. url .. '"', true)
end
