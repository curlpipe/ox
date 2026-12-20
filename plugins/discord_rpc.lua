--[[
Discord RPC v0.3

For showing your use of the Ox editor to other users on Discord
]]--

-- Verify whether the dependencies are installed
discord_rpc = {
    python = not shell.is_windows and python_interop:executable(),
    has_discord_rpc_module = not shell.is_windows and python_interop:has_module("discordrpc"),
    pid = nil,
    doc = "",
}

function discord_rpc:ready()
    return self.python and self.has_discord_rpc_module
end

function discord_rpc:show_rpc()
    if not self:ready() then
        editor:display_error(shell.is_windows and "Discord RPC is unavailable on Windows"
            or "Discord RPC: missing python or discord-rpc python module")
        editor:rerender_feedback_line()
    else
        -- Spawn an rpc process
        local name = editor.file_name or "Untitled"
        local kind = string.lower(editor.document_type:gsub("%+", "p"):gsub("#", "s"):gsub(" ", "_"))
        local code = drpc:gsub("\n", "; ")
        local command = string.format("%s -c \"%s\" 'Ox' 'Editing %s' '%s'", self.python, code, name, kind)
        self.pid = shell:spawn(command)
    end
end

function run_discord_rpc() 
    discord_rpc:show_rpc()
end

function kill_discord_rpc()
    shell:kill(discord_rpc.pid)
end

function check_discord_rpc()
    -- Detect change in document
    if discord_rpc.doc ~= editor.file_path then
        -- Reload the rpc
        kill_discord_rpc()
        discord_rpc.doc = editor.file_path
        after(0, "run_discord_rpc")
    end
end

if discord_rpc:ready() then
    every(5, "check_discord_rpc")
    after(0, "check_discord_rpc")
end

event_mapping["exit"] = function()
    -- Kill the rpc process
    kill_discord_rpc()
end

drpc = [[
import discordrpc
import sys
args = sys.argv[1:]
rpc = discordrpc.RPC(app_id=1294981983146868807, output=False)
rpc.set_activity(state=args[0], details=args[1], small_image=args[2])
rpc.run()
]]
