@{
    Fixture = 'picker'
    App = 'inspect'
    Steps = @(
        'find label:"Choose folder"'
        'screenshot form.png'
        'find role:button label:"Parameter presets"'
        'move role:button label:"Reload manifest"'
        'wait 1000'
        'screenshot reload.png'
        'move role:button label:"Choose files or folders"'
        'frame 2'
        'move role:menuitem label:"Choose folders"'
        'wait 250'
        @{ Find = 'role:menuitem'; Count = 2 }
        'screenshot browse.png'
        'move label:"Select sources"'
        'wait 250'
        @{ Find = 'role:menuitem'; Count = 0 }
        'click label:"Select sources"'
        'find role:menuitem label:"Choose files"'
        'move role:menuitem label:"Choose folders"'
        'screenshot choices.png'
        'key escape'
        @{ Find = 'role:menuitem'; Count = 0 }
    )
}
