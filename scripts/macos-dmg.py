# dmgbuild settings for the macOS installer window: VK Fast on the left, an
# arrow on the background, Applications on the right. Used by CI:
# dmgbuild -s scripts/macos-dmg.py -D app=… -D background=… -D icon=… NAME OUT
import os.path

application = defines["app"]  # noqa: F821 (given by dmgbuild)
name = os.path.basename(application)

format = "UDZO"
filesystem = "HFS+"
# hdiutil underestimates the volume for the universal binary.
size = "256M"
files = [application]
symlinks = {"Applications": "/Applications"}
icon = defines["icon"]  # noqa: F821

background = defines["background"]  # noqa: F821, 540×330 points
# The frame, title bar included: about 300 points of content, centred below.
window_rect = ((200, 160), (540, 332))
default_view = "icon-view"
show_status_bar = False
show_tab_view = False
show_toolbar = False
show_pathbar = False
show_sidebar = False
show_icon_preview = False
include_icon_view_settings = True

arrange_by = None
icon_size = 128
text_size = 13
label_pos = "bottom"
# Centres of the icons; the arrow between them is on the background.
# Icon and label together sit in the middle of the 540×300 content.
icon_locations = {name: (150, 138), "Applications": (390, 138)}
