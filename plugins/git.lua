--[[
Git v0.7

A plug-in for git integration that provides features to: 
 - Choose which files to add to a commit
 - Do a commit
 - Push local commits
 - View diffs
 - See which branch you are on and checkout other branches
 - Pull any changes upstream
]]--

git = {
    status = {},
    branch = "",
    icons = (git or { icons = false }).icons,
    has_git = shell:output("git --version"):find("git version"),
    last_update = nil,
}

function git:ready()
    return self.has_git
end

function git:repo_path()
    local repo_path_output = shell:output("git rev-parse --show-toplevel")
    if repo_path_output == "" or repo_path_output:match("^fatal:") then return nil end
    return repo_path_output:gsub("[\r\n]+", "")
end

function git:refresh_status()
    local cwd = editor.cwd
    local duration_since_update = self.last_update and os.difftime(os.time(), self.last_update)
    if self.cwd ~= cwd or not duration_since_update or duration_since_update > 10 then
        self.cwd = cwd
        self.last_update = os.time()
        local repo_path = self:repo_path()
        if not repo_path then
            self.branch, self.status = "", {}
            return
        end
        local branch, code = shell:output({"git", "rev-parse", "--abbrev-ref", "HEAD"})
        self.branch = code == 0 and branch or ""
        local status_output = shell:output({"git", "status", "--porcelain", "-z"})
        local status = {}
        local entries = status_output:gmatch("([^%z]+)%z")
        for line in entries do
            local staged_status = line:sub(1, 1)
            local unstaged_status = line:sub(2, 2)
            if line:sub(1, 2):match("[RC]") then
                entries() -- The source path follows the destination for renames and copies.
            end
            local file_name = repo_path .. "/" .. line:sub(4)
            local staged
            local modified
            if self.icons then
                staged = "󰸩 "
                modified = "󱇨 "
            else
                staged = "S"
                modified = "M"
            end
            -- M = modified, S = staged
            if staged_status ~= " " and staged_status ~= "?" then
                status[file_name] = staged
            end
            if unstaged_status ~= " " then
                status[file_name] = (status[file_name] or "") .. modified
            end
        end
        self.status = status
    end
end

function git:get_stats()
    local result = shell:output({"git", "--no-pager", "diff", "--numstat", "-z"})

    local files = {}
    local total_insertions = 0
    local total_deletions = 0

    local entries = result:gmatch("([^%z]*)%z")
    for entry in entries do
        local added, removed, file = entry:match("^([^\t]+)\t([^\t]+)\t(.*)$")
        if not file then break end
        if file == "" then
            entries() -- A rename lists the old and new paths in separate fields.
            file = entries()
        end
        if not file then break end
        local insertions = tonumber(added) or 0
        local deletions = tonumber(removed) or 0
        table.insert(files, { file = file, insertions = insertions, deletions = deletions })
        total_insertions = total_insertions + insertions
        total_deletions = total_deletions + deletions
    end

    return {
        files = files,
        total_insertions = total_insertions,
        total_deletions = total_deletions
    }
end

function git:diff(file)
    return shell:output({"git", "--no-pager", "--literal-pathspecs", "diff", "--", file})
end

function git:diff_all()
    return self:diff()
end

function git_branch()
    git:refresh_status()
    if git.branch == "" then
        return "N/A"
    else
        return git.branch:gsub("[\r\n]+", "")
    end
end

function git_status(tab)
    git:refresh_status()
    if tab and shell.is_windows then tab = tab:gsub("\\", "/") end
    for file, state in pairs(git.status) do
        if file == tab then
            if state ~= nil then
                return state
            end
        end
    end
    if git.icons then
        return "󰈤 "
    else
        return "U"
    end
end

function git_init()
    git:refresh_status()
    editor:rerender()
end

-- Initial status grab
after(0, "git_init")

-- When the user saves a document, force a refresh
event_mapping["ctrl_s"] = function()
    git.last_update = nil
    git:refresh_status()
end

-- Export the git command
commands["git"] = function(args)
    -- Check if git is installed
    if not git:ready() then
        editor:display_error("Git: git installation not found")
    else
        local repo_path = git:repo_path()
        if not repo_path then
            return editor:display_error("Git: the current directory is not in a repository")
        end
        if args[1] == "commit" then
            local message = editor:prompt("Message", true)
            if not message or message == "" then return end
            editor:display_info("Committing with message: " .. message)
            local _, code = shell:output({"git", "commit", "-S", "-m", message})
            if code ~= 0 then
                editor:display_error("Failed to commit")
            end
            editor:reset_terminal()
        elseif args[1] == "push" then
            if shell:run('git push') ~= 0 then
                editor:display_error("Failed to push")
            end
        elseif args[1] == "pull" then
            if shell:run('git pull') ~= 0 then
                editor:display_error("Failed to pull")
            end
        elseif args[1] == "add" or args[1] == "reset" then
            local path = args[2] == "all" and repo_path or editor.file_path
            if not path then
                return editor:display_error("Git: save the current file first")
            end
            local _, code = shell:output({"git", "--literal-pathspecs", args[1], "--", path})
            if code ~= 0 then
                editor:display_error("Git: " .. args[1] .. " failed")
            end
        elseif args[1] == "stat" and args[2] == "all" then
            local stats = git:get_stats()
            editor:display_info(string.format(
                "%d files changed: %s insertions, %s deletions", 
                #stats.files, stats.total_insertions, stats.total_deletions
            ))
        elseif args[1] == "stat" then
            local stats = git:get_stats()
            local path = editor.file_path
            if path and shell.is_windows then path = path:gsub("\\", "/") end
            for _, t in ipairs(stats.files) do
                if repo_path .. "/" .. t.file == path then
                    editor:display_info(string.format(
                        "%s: %s insertions, %s deletions",
                        t.file, t.insertions, t.deletions
                    ))
                end
            end
        elseif args[1] == "diff" then
            local all = args[2] == "all"
            local file = editor.file_path
            if not all and not file then
                return editor:display_error("Git: save the current file before viewing its diff")
            end
            local diff, code, error_message
            if all then
                diff, code, error_message = git:diff_all()
            else
                diff, code, error_message = git:diff(file)
            end
            if code ~= 0 then
                return editor:display_error("Git: " .. error_message:gsub("[\r\n].*$", ""))
            end
            editor:new()
            editor:insert(diff)
            editor:set_file_type("Diff")
            editor:set_read_only(true)
            editor:move_top()
        elseif args[1] == "checkout" then
            local branch = args[2]
            if not branch or branch == "" then
                return editor:display_error("Usage: git checkout <branch>")
            end
            if shell:run("git checkout " .. branch) ~= 0 then
                editor:display_error("Failed to checkout branch '" .. branch .. "'")
            end
        end
        -- Refresh state after a git command
        git.last_update = nil
        git:refresh_status()
    end
end
