-- Keep uosc-only shortcuts inactive unless the uosc entry point is loaded.
local bindings = {
	{key = "menu", name = "menu", command = "uosc/menu"},
	{key = "MOUSE_BTN1", name = "mouse-menu", command = "uosc/menu"},
	{key = "s", name = "subtitles", command = "uosc/subtitles"},
	{key = "a", name = "audio", command = "uosc/audio"},
	{key = "p", name = "items", command = "uosc/items"},
	{key = "c", name = "chapters", command = "uosc/chapters"},
	{key = "ENTER", name = "next", command = "uosc/next"},
	{key = "alt+ENTER", name = "delete-file-next", command = "uosc/delete-file-next"},
	{key = "alt+esc", name = "delete-file-quit", command = "uosc/delete-file-quit"},
	{key = "o", name = "open-file", command = "uosc/open-file"},
	{key = "P", name = "keybinds", command = "uosc/keybinds"},
}

local registered = false

local function register_bindings(_, loaded)
	if loaded ~= true or registered then return end
	registered = true

	for _, binding in ipairs(bindings) do
		local command = binding.command
		mp.add_key_binding(binding.key, "uosc-availability-" .. binding.name, function()
			mp.commandv("script-binding", command)
		end)
	end
end

mp.observe_property("user-data/uosc/loaded", "bool", register_bindings)
register_bindings(nil, mp.get_property_bool("user-data/uosc/loaded", false))
