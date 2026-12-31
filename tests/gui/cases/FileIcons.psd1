@{
    Fixture = 'picker'
    App = 'icons'
    Steps = @(
        'wait 350'
        'find label:"Selected 4 items"'
        @{ Find = 'id:file-name-0-0'; Count = 1; LabelPattern = '^S01E01\.eng\.sup$' }
        @{ Find = 'id:file-name-0-1'; Count = 1; LabelPattern = '^Extras\.2026\.mp4$' }
        @{ Find = 'id:file-name-0-2'; Count = 1; LabelPattern = '^S01E01\.A\.Long\.Journey\.Through\.The\.Mountains\.2160p\.HDR\.Directors\.Cut\.mkv$' }
        @{ Find = 'id:file-name-0-3'; Count = 1; LabelPattern = '^poster\.png$' }
        'screenshot files.png'
        'move id:file-name-0-2'
        'wait 1000'
        'screenshot video-path.png'
        'click id:file-0-0-1'
        'wait 350'
        @{ Find = 'id:file-name-0-0'; Count = 1; LabelPattern = '^Extras\.2026\.mp4$' }
        @{ Find = 'id:file-name-0-1'; Count = 1; LabelPattern = '^S01E01\.eng\.sup$' }
        'screenshot reordered.png'
        'move id:file-name-0-0'
        'wait 1000'
        'screenshot folder-path.png'
    )
}
