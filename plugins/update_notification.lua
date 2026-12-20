-- Update Notification v0.3
-- Get the contents of the latest Cargo.toml
local cargo_latest = http.get("https://raw.githubusercontent.com/curlpipe/ox/refs/heads/master/Cargo.toml")
-- Extract the version from the build file
local version
if type(cargo_latest) == "string" then
    local package_section = false
    for line in cargo_latest:gmatch("[^\r\n]+") do
        if line:match("^%s*%[") then
            package_section = line:match("^%s*%[package%]") ~= nil
        elseif package_section then
            version = line:match('^%s*version%s*=%s*"(%d+%.%d+%.%d+)"')
            if version then break end
        end
    end
end
-- Display it to the user
local function newer(candidate, current)
    local major, minor, patch = candidate:match("^(%d+)%.(%d+)%.(%d+)$")
    local current_major, current_minor, current_patch = current:match("^(%d+)%.(%d+)%.(%d+)")
    if not major or not current_major then return false end
    if tonumber(major) ~= tonumber(current_major) then return tonumber(major) > tonumber(current_major) end
    if tonumber(minor) ~= tonumber(current_minor) then return tonumber(minor) > tonumber(current_minor) end
    return tonumber(patch) > tonumber(current_patch)
end

if version and newer(version, editor.version) then
    editor:display_warning("Update to " .. version .. " is available (you have " .. editor.version .. ")")
end

