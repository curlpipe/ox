-- Plug-in management system code

plugin_manager = {}

local function config_path()
    return editor and editor.config_path or home .. "/.oxrc"
end

-- Recognise both quoting styles for load_plugin calls, including indented calls.
function plugin_manager:configured_file(line)
    local _, filename = line:match("^%s*load_plugin%(%s*(['\"])(.-)%1%s*%)")
    return filename
end

local function loads_plugin(line, plugin)
    return plugin_manager:configured_file(line) == plugin .. ".lua"
end

-- Install a plug-in
function plugin_manager:install(plugin)
    -- Check if downloaded / in config
    local downloaded = self:plugin_downloaded(plugin)
    local in_config = self:plugin_in_config(plugin)
    local do_download = false
    local do_enabling = false
    if downloaded and in_config then
        -- Already installed
        local resp = editor:prompt("Plug-in is already installed, would you like to update it? (y/n)")
        if resp == "y" then
            do_download = true
        else
            return false
        end
    elseif not downloaded and not in_config then
        -- No evidence of plug-in on system, get installing
        do_download = true
        do_enabling = true
    elseif not downloaded and in_config then
        -- Somehow, the user has it enabled, but it isn't downloaded
        local resp = editor:prompt("Plugin already enabled, start download? (y/n)")
        if resp == "y" then
            do_download = true
        else
            return false
        end
    elseif downloaded and not in_config then
        -- The user has managed to download it, but they haven't enabled it
        local resp = editor:prompt("Plugin already downloaded, enable plug-in? (y/n)")
        if resp == "y" then
            do_enabling = true
        else
            return false
        end
    end
    -- Do the installing
    if do_download then
        local result = plugin_manager:download_plugin(plugin)
        if result ~= nil then
            editor:display_error(result)
            return true
        end
    end
    if do_enabling then
        local result = plugin_manager:append_to_config(plugin)
        if result ~= nil then
            editor:display_error(result)
            return true
        end
    end
    -- Reload configuration file and plugins just to be safe
    editor:reload_plugins()
    editor:reset_terminal()
    editor:display_info("Plugin was installed successfully")
    return true
end

-- Uninstall a plug-in
function plugin_manager:uninstall(plugin)
    -- Check if downloaded / in config
    local downloaded = self:plugin_downloaded(plugin)
    local in_config = self:plugin_in_config(plugin)
    local is_builtin = self:plugin_is_builtin(plugin)
    if not downloaded and not in_config then
        editor:display_error("Plugin is not installed")
        return
    end
    if downloaded and not is_builtin then
        local result = plugin_manager:remove_plugin(plugin)
        if result ~= nil then
            editor:display_error(result)
            return
        end
    end
    if in_config then
        local result = plugin_manager:remove_from_config(plugin)
        if result ~= nil then
            editor:display_error(result)
            return
        end
    end
    -- Reload configuration file and plugins just to be safe
    editor:reload_plugins()
    editor:reset_terminal()
    editor:display_info("Plugin was uninstalled successfully")
end

-- Get the status of the plug-ins including how many are installed and which ones
function plugin_manager:status()
    local count = 0
    local list = ""
    for _, v in ipairs(builtins) do
        count = count + 1
        list = list .. (v:match("(.+)%.lua$") or v) .. " "
    end
    for _, v in ipairs(plugins) do
        count = count + 1
        list = list .. (v:match("([^/\\]+)%.lua$") or v) .. " "
    end
    editor:display_info(tostring(count) .. " plug-ins installed: " .. list)
end

-- Verify whether or not a plug-in is built-in
function plugin_manager:plugin_is_builtin(plugin)
    return is_builtin_plugin(plugin .. ".lua")
end

-- Verify whether or not a plug-in is downloaded
function plugin_manager:plugin_downloaded(plugin)
    local base = plugin .. ".lua"
    local path_cross = base
    local path_unix = home .. "/.config/ox/" .. base
    local path_win = home .. "/ox/" .. base
    local installed = editor:file_exists(path_cross) or editor:file_exists(path_unix) or editor:file_exists(path_win)
    return installed or self:plugin_is_builtin(plugin)
end

-- Download a plug-in from the ox repository
function plugin_manager:download_plugin(plugin)
    -- Download the plug-in code
    local url = "https://raw.githubusercontent.com/curlpipe/ox/refs/heads/master/plugins/" .. plugin .. ".lua"
    local resp = http.get(url)
    if resp == "404: Not Found" then
        return "Plug-in not found in repository"
    end
    if type(resp) ~= "string" or resp:match("^%s*$") or not load(resp, plugin, "t") then
        return "Download for " .. plugin .. " did not contain a valid Lua script"
    end
    local path = plugin_path .. path_sep .. plugin .. ".lua"
    local ok, err = pcall(function()
        editor:create_path(editor:parent_path(path) .. path_sep)
        editor:write_file(path, resp)
    end)
    if not ok then return "Could not install " .. plugin .. ": " .. tostring(err) end
end

-- Remove a plug-in from the configuration directory
function plugin_manager:remove_plugin(plugin)
    if not editor:delete_file(plugin_path .. path_sep .. plugin .. ".lua") then
        return "Plugin removal cancelled"
    end
end

-- Verify whether the plug-in is being imported in the configuration file
function plugin_manager:plugin_in_config(plugin)
    local data = editor:read_file(config_path()) or ""
    for line in data:gmatch("[^\r\n]+") do
        if loads_plugin(line, plugin) then return true end
    end
    return false
end

-- Apply a change to the configuration file
local function update_config(transform)
    local path = config_path()
    local ok, err = pcall(function()
        editor:write_file(path, transform(editor:read_file(path) or ""))
    end)
    if not ok then return "Failed to update configuration: " .. tostring(err) end
end

-- Append the plug-in import code to the configuration file so it is loaded
function plugin_manager:append_to_config(plugin)
    return update_config(function(data)
        if data ~= "" and data:sub(-1) ~= "\n" then data = data .. "\n" end
        return data .. 'load_plugin("' .. plugin .. '.lua")\n'
    end)
end

-- Remove plug-in import code from the configuration file
function plugin_manager:remove_from_config(plugin)
    return update_config(function(data)
        local lines = {}
        for line in data:gmatch("[^\n]*\n?") do
            if not loads_plugin(line, plugin) then lines[#lines + 1] = line end
        end
        return table.concat(lines)
    end)
end

function plugin_manager:version_marker(line)
    return line:match("(v%d+%.%d+)")
end

-- Find the local version of a plug-in that is installed
function plugin_manager:local_version(plugin)
    local data = editor:read_file(plugin_path .. path_sep .. plugin .. ".lua")
    if not data then return nil end
    local lines = data:gmatch("([^\n]*)\n?")
    for _ = 1, 10 do
        local line = lines()
        if not line then break end
        local version = self:version_marker(line)
        if version then return version end
    end
end

-- Find the latest online version of a plug-in
function plugin_manager:latest_version(plugin)
    -- Download the plug-in's source
    local url = "https://raw.githubusercontent.com/curlpipe/ox/refs/heads/master/plugins/" .. plugin .. ".lua"
    local resp = http.get(url)
    if type(resp) ~= "string" or resp == "404: Not Found" then return nil end
    -- Scan the remote source for its first version indicator.
    local version = nil
    for line in resp:gmatch("[^\r\n]+") do
        -- See if there is a match
        local match = self:version_marker(line)
        if match then
            version = match
            break
        end
    end
    return version
end

commands["plugin"] = function(arguments)
    if arguments[1] == "install" or arguments[1] == "uninstall" then
        local name = arguments[2]
        if not name or not (name:match("^[%w_-]+$") or name:match("^themes/[%w_-]+$")) then
            return editor:display_error("Usage: plugin " .. arguments[1] .. " <name>")
        end
    end
    if arguments[1] == "install" then
        local result = plugin_manager:install(arguments[2])
        if not result then
            editor:display_info("Plug-in installation cancelled")
        end
    elseif arguments[1] == "uninstall" then
        plugin_manager:uninstall(arguments[2])
    elseif arguments[1] == "status" then
        plugin_manager:status()
    elseif arguments[1] == "update" then
        if #plugins == 0 then
            return editor:display_info("0 plug-ins updated. No downloaded plug-ins are enabled.")
        end
        editor:display_info("Please wait whilst versions are checked...")
        editor:rerender_feedback_line()
        local outdated = {}
        local updated, unavailable = 0, 0
        for _, plugin in ipairs(plugins) do
            local name = plugin:match("([^/\\]+)%.lua$")
            if name then
                local local_copy = plugin_manager:local_version(name)
                local latest_copy = plugin_manager:latest_version(name)
                if not latest_copy then
                    unavailable = unavailable + 1
                elseif local_copy ~= latest_copy then
                    table.insert(outdated, {name, local_copy or "unknown", latest_copy})
                end
            end
        end
        for _, data in ipairs(outdated) do
            local name = data[1]
            local local_copy = data[2]
            local latest_copy = data[3]
            local response = editor:prompt(
                string.format(
                    "%s needs an update: you have %s, latest is %s, update plugin? (y/n)",
                    name,
                    local_copy,
                    latest_copy
                )
            )
            if response == "y" then
                editor:display_info("Updating " .. name .. ", please wait...")
                editor:rerender_feedback_line()
                local result = plugin_manager:download_plugin(name)
                if result ~= nil then
                    editor:display_error(updated .. " updated. Failed to update " .. name .. ": " .. result)
                    return
                end
                updated = updated + 1
            end
        end
        local summary = string.format("Plug-ins: %d updated, %d skipped", updated, #outdated - updated)
        if unavailable > 0 then
            editor:display_warning(summary .. ", " .. unavailable .. " unavailable")
        elseif #outdated == 0 then
            editor:display_info("0 plug-ins updated. All enabled plug-ins are up to date.")
        else
            editor:display_info(summary)
        end
    else
        editor:display_error("Usage: plugin install | uninstall | status | update")
    end
end
