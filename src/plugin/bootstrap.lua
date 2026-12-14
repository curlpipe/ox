-- Bootstrap code provides plug-ins and configuration with APIs and other utilities
home = os.getenv("HOME") or os.getenv("USERPROFILE")
path_sep = package.config:sub(1,1)

if path_sep == "\\" then
    plugin_path = home .. "\\ox"
else
    plugin_path = home .. "/.config/ox"
end

function file_exists(file_path)
    local file = io.open(file_path, "r")
    if file then
        file:close()
        return true
    else
        return false
    end
end

function dir_exists(dir_path)
    -- Check if the directory exists using the appropriate command
    local is_windows = package.config:sub(1, 1) == '\\'  -- Check if Windows
    local command
    if is_windows then
        command = "if exist \"" .. dir_path .. "\" (exit 0) else (exit 1)"
    else
        command = "if [ -d \"" .. dir_path .. "\" ]; then exit 0; else exit 1; fi"
    end
    -- Execute the command
    return shell:run(command) == 0
end

plugins = {}
builtins = {}
plugin_issues = false
global_event_mapping = {}

-- Keep each script's listeners before giving the next script a fresh table.
function merge_event_mapping()
    for key, f in pairs(event_mapping) do
        if global_event_mapping[key] ~= nil then
            table.insert(global_event_mapping[key], f)
        else
            global_event_mapping[key] = {f}
        end
    end
    event_mapping = {}
end

function run_plugin(loader, ...)
    merge_event_mapping()
    loader(...)
end

function load_plugin(base)
    path_cross = base
    path_unix = home .. "/.config/ox/" .. base
    path_win = home .. "\\ox\\" .. base
    if file_exists(path_cross) then
        path = path_cross
    elseif file_exists(path_unix) then
        path = path_unix
    elseif file_exists(path_win) then
        path = path_win
    else
        path = nil
        -- Prevent warning if plug-in is built-in
        local is_autoindent = base:match("autoindent.lua$") ~= nil
        local is_pairs = base:match("pairs.lua$") ~= nil
        local is_quickcomment = base:match("quickcomment.lua$") ~= nil
        if not is_pairs and not is_autoindent and not is_quickcomment then
            -- Issue warning if plug-in is not builtin
            print("[WARNING] Failed to load plugin " .. base)
            plugin_issues = true
        else
            table.insert(builtins, base)
        end
    end
    if path ~= nil then
        plugins[#plugins + 1] = path
    end
end

-- Command line interaction
shell = {
    is_windows = path_sep == "\\",
}

function shell:run(cmd)
    -- Runs a command (silently) and return the exit code
    if self.is_windows then
        local _, status = process_output(cmd .. " > NUL 2>&1")
        return status
    end
    return select(3, os.execute(cmd .. " > /dev/null 2>&1"))
end

function shell:output(command, stdout_only)
    -- An argument list runs directly and returns stdout, exit status, and stderr.
    if type(command) == "table" then
        return process_output(command[1], {table.unpack(command, 2)})
    end
    -- Run a shell command and capture stdout and stderr.
    if not stdout_only then command = command .. " 2>&1" end
    if self.is_windows then
        local output, status, err = process_output(command)
        return status == -1 and err or output
    end
    local handle = io.popen(command)
    local output = handle:read("*a")
    handle:close()
    return output
end

function shell:spawn(cmd)
    -- Spawns a command (silently), and have it run in the background
    -- Returns PID so process can be killed later
    if self.is_windows then
        editor:display_error("Shell spawning is unavailable on Windows")
        editor:rerender_feedback_line()
        return nil
    else
        local command = cmd .. " > /dev/null 2>&1 & echo $!"
        return (self:output(command):gsub("%s+", ""))
    end
end

function shell:kill(pid)
    if pid == nil then return end
    if self.is_windows then
        editor:display_error("Shell spawning is unavailable on Windows")
        editor:rerender_feedback_line()
        return nil
    else
        shell:run("kill " .. tostring(pid))
    end
end

-- Python interoperability tools
python_interop = {}

function python_interop:executable()
    for _, python in ipairs({"python", "python3"}) do
        local output, status, err = shell:output({python, "--version"})
        if status == 0 and (output .. err):match("^Python %d") then return python end
    end
end

function python_interop:installation()
    local python = self:executable()
    if python then return python == "python3" and 3 or 2 end
end

function python_interop:has_module(module_name)
    if type(module_name) ~= "string" then return false end
    local python = self:executable()
    if not python then return false end
    local _, status = shell:output({python, "-c",
        "import importlib, sys; importlib.import_module(sys.argv[1])", module_name})
    return status == 0
end

-- Behaviour for compiling / running projects
runner = {
    ["Rust"] = {
        compile = "cargo build",
        run = "cargo run",
    },
    ["Python"] = {
        compile = nil,
        run = "python -i {file_path}",
    },
    ["Ruby"] = {
        compile = nil,
        run = "irb -r {file_path}",
    },
}

-- Add types for built-in file type detection
file_types = {
    ["ABAP"] = {
        icon = "󰅩 ",
        files = {},
        extensions = {"abap"},
        modelines = {},
        color = "darkblue",
    },
    ["Ada"] = {
        icon = "",
        files = {},
        extensions = {"ada", "adb", "ads"},
        modelines = {},
        color = "green",
    },
    ["AutoHotkey"] = {
        icon = " ",
        files = {},
        extensions = {"ahk", "ahkl"},
        modelines = {},
        color = "green",
    },
    ["AppleScript"] = {
        icon = "",
        files = {},
        extensions = {"applescript", "scpt"},
        modelines = {},
        color = "grey",
    },
    ["Arc"] = {
        icon = "󰅩 ",
        files = {},
        extensions = {"arc"},
        modelines = {},
        color = "pink",
    },
    ["ASP"] = {
        icon = "󰅩 ",
        files = {},
        extensions = {"asp", "asax", "ascx", "ashx", "asmx", "aspx", "axd"},
        modelines = {},
        color = "lightblue",
    },
    ["ActionScript"] = {
        icon = "󰑷 ",
        files = {},
        extensions = {"as"},
        modelines = {},
        color = "orange",
    },
    ["AGS Script"] = {
        icon = "󰅩 ",
        files = {},
        extensions = {"asc", "ash"},
        modelines = {},
        color = "purple",
    },
    ["Assembly"] = {
        icon = " ",
        files = {},
        extensions = {"asm", "nasm", "s", "S"},
        modelines = {},
        color = "grey",
    },
    ["Awk"] = {
        icon = "󰅩 ",
        files = {},
        extensions = {"awk", "auk", "gawk", "mawk", "nawk"},
        modelines = {"#!\\s*/usr/bin/(env )?awk"},
        color = "red",
    },
    ["Batch"] = {
        icon = "󰆍 ",
        files = {},
        extensions = {"bat", "cmd"},
        modelines = {},
        color = "grey",
    },
    ["Brainfuck"] = {
        icon = " ",
        files = {},
        extensions = {"b", "bf"},
        modelines = {},
        color = "yellow",
    },
    ["C"] = {
        icon = " ",
        files = {},
        extensions = {"c", "i"},
        modelines = {},
        color = "lightblue",
    },
    ["CMake"] = {
        icon = " ",
        files = {"CMakeLists.txt"},
        extensions = {"cmake"},
        modelines = {},
        color = "green",
    },
    ["Cobol"] = {
        icon = "󰅩 ",
        files = {},
        extensions = {"cbl", "cobol", "cob", "cpy"},
        modelines = {},
        color = "purple",
    },
    ["Java"] = {
        icon = " ",
        files = {},
        extensions = {"class", "java"},
        modelines = {},
        color = "orange",
    },
    ["Clojure"] = {
        icon = " ",
        files = {},
        extensions = {"clj", "cl2", "cljs", "cljx", "cljc", "edn"},
        modelines = {},
        color = "lightblue",
    },
    ["CoffeeScript"] = {
        icon = " ",
        files = {},
        extensions = {"coffee"},
        modelines = {},
        color = "brown",
    },
    ["Crystal"] = {
        icon = " ",
        files = {},
        extensions = {"cr", "crystal"},
        modelines = {},
        color = "grey",
    },
    ["Cuda"] = {
        icon = " ",
        files = {},
        extensions = {"cu", "cuh"},
        modelines = {},
        color = "green",
    },
    ["C++"] = {
        icon = " ",
        files = {},
        extensions = {"cpp", "cxx", "c++", "cc", "ixx", "C"},
        modelines = {},
        color = "darkblue",
    },
    ["C#"] = {
        icon = " ",
        files = {},
        extensions = {"cs", "cshtml", "csx", "csproj"},
        modelines = {},
        color = "purple",
    },
    ["CSS"] = {
        icon = " ",
        files = {},
        extensions = {"css"},
        modelines = {},
        color = "purple",
    },
    ["CSV"] = {
        icon = " ",
        files = {},
        extensions = {"csv"},
        modelines = {},
        color = "grey",
    },
    ["CUE"] = {
        icon = " ",
        files = {},
        extensions = {"cue"},
        modelines = {},
        color = "lightblue",
    },
    ["D"] = {
        icon = " ",
        files = {},
        extensions = {"d", "di"},
        modelines = {},
        color = "red",
    },
    ["Dart"] = {
        icon = " ",
        files = {},
        extensions = {"dart"},
        modelines = {},
        color = "lightblue",
    },
    ["Diff"] = {
        icon = " ",
        files = {},
        extensions = {"diff", "patch"},
        modelines = {},
        color = "green",
    },
    ["Dockerfile"] = {
        icon = " ",
        files = {"Dockerfile", "Containerfile", "dockerfile", "containerfile"},
        extensions = {"dockerfile", "containerfile"},
        modelines = {},
        color = "lightblue",
    },
    ["dotenv"] = {
        icon = " ",
        files = {
            ".env", ".env.local", ".env.example", ".env.sample", ".env.template",
            ".env.development", ".env.production", ".env.test",
            ".env.development.local", ".env.production.local", ".env.test.local",
        },
        extensions = {"env", "dotenv"},
        modelines = {},
        color = "yellow",
    },
    ["Elixir"] = {
        icon = " ",
        files = {},
        extensions = {"ex", "exs"},
        modelines = {},
        color = "purple",
    },
    ["Elm"] = {
        icon = " ",
        files = {},
        extensions = {"elm"},
        modelines = {},
        color = "lightblue",
    },
    ["Emacs Lisp"] = {
        icon = " ",
        files = {},
        extensions = {"el"},
        modelines = {},
        color = "purple",
    },
    ["ERB"] = {
        icon = "󰅩 ",
        files = {},
        extensions = {"erb"},
        modelines = {},
        color = "red",
    },
    ["Erlang"] = {
        icon = " ",
        files = {},
        extensions = {"erl", "es", "hrl", "escript"},
        modelines = {},
        color = "red",
    },
    ["F#"] = {
        icon = " ",
        files = {},
        extensions = {"fs", "fsi", "fsx"},
        modelines = {},
        color = "lightblue",
    },
    ["FORTRAN"] = {
        icon = "󱈚 ",
        files = {},
        extensions = {"f", "f90", "fpp", "for", "ftn", "f77", "f95", "f03", "f08", "f18", "F", "F77", "F90", "F95", "F03", "F08", "F18", "FPP"},
        modelines = {},
        color = "purple",
    },
    ["Fish"] = {
        icon = " ",
        files = {},
        extensions = {"fish"},
        modelines = {"#!\\s*/usr/bin/(env )?fish"},
        color = "orange",
    },
    ["Forth"] = {
        icon = "󰅩 ",
        files = {},
        extensions = {"fth"},
        modelines = {},
        color = "red",
    },
    ["ANTLR"] = {
        icon = "󰅩 ",
        files = {},
        extensions = {"g4"},
        modelines = {},
        color = "red",
    },
    ["GDScript"] = {
        icon = " ",
        files = {},
        extensions = {"gd"},
        modelines = {},
        color = "darkblue",
    },
    ["GLSL"] = {
        icon = " ",
        files = {},
        extensions = {"glsl", "vert", "shader", "geo", "fshader", "vrx", "vsh", "vshader", "frag", "geom", "tesc", "tese", "comp"},
        modelines = {},
        color = "lightblue",
    },
    ["Gnuplot"] = {
        icon = " ",
        files = {},
        extensions = {"gnu", "gp", "plot"},
        modelines = {},
        color = "grey",
    },
    ["Go"] = {
        icon = "",
        files = {},
        extensions = {"go"},
        modelines = {},
        color = "lightblue",
    },
    ["GraphQL"] = {
        icon = "󰡷 ",
        files = {},
        extensions = {"graphql", "gql"},
        modelines = {},
        color = "pink",
    },
    ["Groovy"] = {
        icon = " ",
        files = {},
        extensions = {"groovy", "gvy", "gradle"},
        modelines = {},
        color = "lightblue",
    },
    ["Haxe"] = {
        icon = " ",
        files = {},
        extensions = {"hx"},
        modelines = {},
        color = "orange",
    },
    ["HCL"] = {
        icon = " ",
        files = {},
        extensions = {"tf", "tfvars", "hcl"},
        modelines = {},
        color = "purple",
    },
    ["HLSL"] = {
        icon = "󰅩 ",
        files = {},
        extensions = {"hlsl", "hlsli", "fx", "fxh"},
        modelines = {},
        color = "darkblue",
    },
    ["C Header"] = {
        icon = " ",
        files = {},
        extensions = {"h"},
        modelines = {},
        color = "lightblue",
    },
    ["Haml"] = {
        icon = "",
        files = {},
        extensions = {"haml"},
        modelines = {},
        color = "yellow",
    },
    ["Handlebars"] = {
        icon = "󰅩 ",
        files = {},
        extensions = {"handlebars", "hbs"},
        modelines = {},
        color = "brown",
    },
    ["Haskell"] = {
        icon = " ",
        files = {},
        extensions = {"hs"},
        modelines = {},
        color = "purple",
    },
    ["C++ Header"] = {
        icon = " ",
        files = {},
        extensions = {"hpp", "hh", "hxx", "h++"},
        modelines = {},
        color = "darkblue",
    },
    ["HTML"] = {
        icon = " ",
        files = {},
        extensions = {"html", "htm", "xhtml"},
        modelines = {},
        color = "orange",
    },
    ["INI"] = {
        icon = " ",
        files = {},
        extensions = {"ini", "cfg"},
        modelines = {},
        color = "grey",
    },
    ["Arduino"] = {
        icon = " ",
        files = {},
        extensions = {"ino"},
        modelines = {},
        color = "lightblue",
    },
    ["J"] = {
        icon = " ",
        files = {},
        extensions = {"ijs"},
        modelines = {},
        color = "lightblue",
    },
    ["jq"] = {
        icon = " ",
        files = {},
        extensions = {"jq"},
        modelines = {"#!\\s*/(?:usr/)?bin/(?:env\\s+(?:-S\\s+)?)?jq(?:\\s+.*)?"},
        color = "grey",
    },
    ["JSON"] = {
        icon = " ",
        files = {},
        extensions = {"json"},
        modelines = {},
        color = "grey",
    },
    ["JSON5"] = {
        icon = " ",
        files = {},
        extensions = {"json5"},
        modelines = {},
        color = "grey",
    },
    ["JSONC"] = {
        icon = " ",
        files = {},
        extensions = {"jsonc"},
        modelines = {},
        color = "grey",
    },
    ["JSX"] = {
        icon = " ",
        files = {},
        extensions = {"jsx"},
        modelines = {},
        color = "lightblue",
    },
    ["JavaScript"] = {
        icon = " ",
        files = {},
        extensions = {"js", "mjs", "cjs"},
        modelines = {"#!\\s*/usr/bin/(env )?node"},
        color = "yellow",
    },
    ["Julia"] = {
        icon = " ",
        files = {},
        extensions = {"jl"},
        modelines = {},
        color = "lightblue",
    },
    ["Kotlin"] = {
        icon = " ",
        files = {},
        extensions = {"kt", "ktm", "kts"},
        modelines = {},
        color = "purple",
    },
    ["Less"] = {
        icon = " ",
        files = {},
        extensions = {"less"},
        modelines = {},
        color = "lightblue",
    },
    ["LLVM"] = {
        icon = "󰅩 ",
        files = {},
        extensions = {"ll"},
        modelines = {},
        color = "lightblue",
    },
    ["Lex"] = {
        icon = "󰅩 ",
        files = {},
        extensions = {"l", "lex"},
        modelines = {},
        color = "grey",
    },
    ["Lua"] = {
        icon = " ",
        files = {".oxrc"},
        extensions = {"lua"},
        modelines = {"#!\\s*/usr/bin/(env )?lua"},
        color = "darkblue",
    },
    ["LiveScript"] = {
        icon = " ",
        files = {},
        extensions = {"ls"},
        modelines = {},
        color = "lightblue",
    },
    ["LOLCODE"] = {
        icon = "󰅩 ",
        files = {},
        extensions = {"lol"},
        modelines = {},
        color = "red",
    },
    ["Common Lisp"] = {
        icon = " ",
        files = {},
        extensions = {"lisp", "asd", "lsp"},
        modelines = {},
        color = "grey",
    },
    ["Log file"] = {
        icon = " ",
        files = {},
        extensions = {"log"},
        modelines = {},
        color = "grey",
    },
    ["M4"] = {
        icon = "󰅩 ",
        files = {},
        extensions = {"m4"},
        modelines = {},
        color = "darkblue",
    },
    ["Groff"] = {
        icon = "󰅩 ",
        files = {},
        extensions = {"man", "roff"},
        modelines = {},
        color = "grey",
    },
    ["Matlab"] = {
        icon = " ",
        files = {},
        extensions = {"m", "matlab"},
        modelines = {},
        color = "orange",
    },
    ["Meson"] = {
        icon = " ",
        files = {"meson.build", "meson.options", "meson_options.txt"},
        extensions = {"meson"},
        modelines = {},
        color = "purple",
    },
    ["Nushell"] = {
        icon = " ",
        files = {},
        extensions = {"nu"},
        modelines = {"#!\\s*/(?:usr/)?bin/(?:env\\s+(?:-S\\s+)?)?nu(?:\\s+.*)?"},
        color = "green",
    },
    ["Objective-C"] = {
        icon = " ",
        files = {},
        extensions = {"mm", "objc"},
        modelines = {},
        color = "lightblue",
    },
    ["OCaml"] = {
        icon = " ",
        files = {},
        extensions = {"ml", "mli"},
        modelines = {},
        color = "orange",
    },
    ["Makefile"] = {
        icon = " ",
        files = {"Makefile", "makefile", "GNUmakefile", "gnumakefile"},
        extensions = {"mk", "mak", "makefile", "gnumakefile"},
        modelines = {},
        color = "grey",
    },
    ["Markdown"] = {
        icon = " ",
        files = {},
        extensions = {"md", "markdown", "mdown"},
        modelines = {},
        color = "grey",
    },
    ["NGINX"] = {
        icon = " ",
        files = {"nginx.conf"},
        extensions = {"nginx"},
        modelines = {},
        color = "green",
    },
    ["Nim"] = {
        icon = " ",
        files = {},
        extensions = {"nim", "nims", "nimble"},
        modelines = {},
        color = "yellow",
    },
    ["Nix"] = {
        icon = " ",
        files = {},
        extensions = {"nix"},
        modelines = {},
        color = "lightblue",
    },
    ["NumPy"] = {
        icon = "󰘨 ",
        files = {},
        extensions = {"numpy"},
        modelines = {},
        color = "darkblue",
    },
    ["OpenCL"] = {
        icon = "󰅩 ",
        files = {},
        extensions = {"opencl", "cl"},
        modelines = {},
        color = "green",
    },
    ["PHP"] = {
        icon = "󰌟 ",
        files = {},
        extensions = {"php"},
        modelines = {"#!\\s*/usr/bin/(env )?php"},
        color = "lightblue",
    },
    ["Pascal"] = {
        icon = "󰅩 ",
        files = {},
        extensions = {"pas", "pp", "dpr", "lpr"},
        modelines = {},
        color = "darkblue",
    },
    ["Perl"] = {
        icon = " ",
        files = {},
        extensions = {"cgi", "pl", "pm", "perl", "pod"},
        modelines = {"#!\\s*/usr/bin/(env )?perl"},
        color = "lightblue",
    },
    ["PowerShell"] = {
        icon = "󰨊 ",
        files = {},
        extensions = {"ps1", "psl", "psm1", "psd1"},
        modelines = {"#!\\s*/(?:usr/)?bin/(?:env\\s+(?:-S\\s+)?)?pwsh(?:\\s+.*)?"},
        color = "lightblue",
    },
    ["Prolog"] = {
        icon = " ",
        files = {},
        extensions = {"prolog", "pro"},
        modelines = {},
        color = "orange",
    },
    ["Protocol Buffers"] = {
        icon = " ",
        files = {},
        extensions = {"proto"},
        modelines = {},
        color = "lightblue",
    },
    ["Python"] = {
        icon = " ",
        files = {},
        extensions = {"py", "pyw"},
        modelines = {"#!\\s*/usr/bin/(env )?python3?"},
        color = "lightblue",
    },
    ["Cython"] = {
        icon = " ",
        files = {},
        extensions = {"pyx", "pxd", "pxi"},
        modelines = {},
        color = "darkblue",
    },
    ["R"] = {
        icon = " ",
        files = {},
        extensions = {"r", "rproj", "R", "Rproj"},
        modelines = {},
        color = "darkblue",
    },
    ["reStructuredText"] = {
        icon = "󰊄",
        files = {},
        extensions = {"rst"},
        modelines = {},
        color = "grey",
    },
    ["Raku"] = {
        icon = " ",
        files = {},
        extensions = {"raku", "rakumod", "rakutest", "rakudoc", "p6", "pm6"},
        modelines = {"#!\\s*/(?:usr/)?bin/(?:env\\s+(?:-S\\s+)?)?raku(?:\\s+.*)?"},
        color = "purple",
    },
    ["Racket"] = {
        icon = "󰅩 ",
        files = {},
        extensions = {"rkt"},
        modelines = {},
        color = "red",
    },
    ["Rego"] = {
        icon = " ",
        files = {},
        extensions = {"rego"},
        modelines = {},
        color = "green",
    },
    ["Ruby"] = {
        icon = " ",
        files = {},
        extensions = {"rb", "ruby"},
        modelines = {"#!\\s*/usr/bin/(env )?ruby"},
        color = "red",
    },
    ["Rust"] = {
        icon = " ",
        files = {},
        extensions = {"rs"},
        modelines = {"#!\\s*/usr/bin/(env )?rust"},
        color = "orange",
    },
    ["Shell"] = {
        icon = " ",
        files = {".bashrc", ".bash_profile", ".bash_login", ".bash_logout", ".bash_aliases"},
        extensions = {"sh", "bash", "bash_profile", "bashrc"},
        modelines = {
            "#!\\s*/(?:usr/)?bin/(?:sh|bash)(?:\\s+.*)?",
            "#!\\s*/usr/bin/env\\s+(?:-S\\s+)?bash(?:\\s+.*)?",
        },
        color = "grey",
    },
    ["SCSS"] = {
        icon = " ",
        files = {},
        extensions = {"scss"},
        modelines = {},
        color = "pink",
    },
    ["Solidity"] = {
        icon = " ",
        files = {},
        extensions = {"sol"},
        modelines = {},
        color = "grey",
    },
    ["SQL"] = {
        icon = " ",
        files = {},
        extensions = {"sql", "sqlproj"},
        modelines = {},
        color = "lightblue",
    },
    ["Sass"] = {
        icon = " ",
        files = {},
        extensions = {"sass"},
        modelines = {},
        color = "pink",
    },
    ["Scala"] = {
        icon = "",
        files = {},
        extensions = {"scala", "sc"},
        modelines = {},
        color = "red",
    },
    ["Scheme"] = {
        icon = "",
        files = {},
        extensions = {"scm", "ss", "sld", "rktd"},
        modelines = {},
        color = "grey",
    },
    ["Smalltalk"] = {
        icon = "󰅩 ",
        files = {},
        extensions = {"st"},
        modelines = {},
        color = "lightblue",
    },
    ["Swift"] = {
        icon = " ",
        files = {},
        extensions = {"swift"},
        modelines = {},
        color = "orange",
    },
    ["TOML"] = {
        icon = " ",
        files = {},
        extensions = {"toml"},
        modelines = {},
        color = "orange",
    },
    ["Tcl"] = {
        icon = "󰅩 ",
        files = {},
        extensions = {"tcl", "tk"},
        modelines = {"#!\\s*/usr/bin/(env )?tcl"},
        color = "red",
    },
    ["TeX"] = {
        icon = " ",
        files = {},
        extensions = {"tex", "ltx"},
        modelines = {},
        color = "grey",
    },
    ["TypeScript"] = {
        icon = " ",
        files = {},
        extensions = {"ts", "tsx", "mts", "cts"},
        modelines = {},
        color = "darkblue",
    },
    ["Plain Text"] = {
        icon = " ",
        files = {},
        extensions = {"txt"},
        modelines = {},
        color = "grey",
    },
    ["Vala"] = {
        icon = " ",
        files = {},
        extensions = {"vala"},
        modelines = {},
        color = "purple",
    },
    ["V"] = {
        icon = " ",
        files = {},
        extensions = {"vlang"},
        modelines = {},
        color = "lightblue",
    },
    ["Verilog"] = {
        icon = " ",
        files = {},
        extensions = {"v", "vh", "sv", "svh"},
        modelines = {},
        color = "lightblue",
    },
    ["Visual Basic"] = {
        icon = "󰯁 ",
        files = {},
        extensions = {"vb", "vbs"},
        modelines = {},
        color = "purple",
    },
    ["Vue"] = {
        icon = " ",
        files = {},
        extensions = {"vue"},
        modelines = {},
        color = "green",
    },
    ["Logos"] = {
        icon = "󰅩 ",
        files = {},
        extensions = {"xm", "x", "xi"},
        modelines = {},
        color = "red",
    },
    ["WebAssembly Text"] = {
        icon = " ",
        files = {},
        extensions = {"wat", "wast"},
        modelines = {},
        color = "purple",
    },
    ["WGSL"] = {
        icon = " ",
        files = {},
        extensions = {"wgsl"},
        modelines = {},
        color = "lightblue",
    },
    ["XML"] = {
        icon = "󰅩 ",
        files = {},
        extensions = {"xml"},
        modelines = {},
        color = "lightblue",
    },
    ["Yacc"] = {
        icon = "󰅩 ",
        files = {},
        extensions = {"y", "yacc"},
        modelines = {},
        color = "grey",
    },
    ["Yaml"] = {
        icon = "󰅩 ",
        files = {},
        extensions = {"yaml", "yml"},
        modelines = {},
        color = "red",
    },
    ["Bison"] = {
        icon = "󰅩 ",
        files = {},
        extensions = {"yxx"},
        modelines = {},
        color = "grey",
    },
    ["Zig"] = {
        icon = " ",
        files = {},
        extensions = {"zig", "zon"},
        modelines = {},
        color = "orange",
    },
    ["Zsh"] = {
        icon = " ",
        files = {".zshrc", ".zshenv", ".zprofile", ".zlogin", ".zlogout"},
        extensions = {"zsh", "zshrc", "zshenv", "zprofile", "zlogin", "zlogout"},
        modelines = {
            "#!\\s*/(?:usr/)?bin/zsh(?:\\s+.*)?",
            "#!\\s*/usr/bin/env\\s+(?:-S\\s+)?zsh(?:\\s+.*)?",
        },
        color = "orange",
    },
}
