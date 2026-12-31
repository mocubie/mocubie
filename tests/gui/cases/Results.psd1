@{
    Fixture = 'results'
    App = 'report'
    Steps = @(
        @{ Find = 'id:form-status'; Count = 1; LabelPattern = '^success\s+·\s+00:04:13$' }
        'find id:open-0'
        'find id:open-list-0'
        'click role:button label:"Parameter presets"'
        'click role:menuitem label:"Add preset"'
        'wait 250'
        'find label:"Preset name"'
        @{ Find = 'label:"Save input and output paths"'; Count = 0 }
        'click id:dismiss'
        'wait 250'
        @{ Find = 'id:preview-0'; Count = 0 }
        @{ Find = 'id:preview-list-0'; Count = 0 }
        'screenshot results.png'
        'click id:path-0 right'
        'find role:menuitem label:"Open"'
        'find role:menuitem label:"Copy full path"'
        @{ Find = 'role:menuitem label:"Preview"'; Count = 0 }
        'screenshot link-menu.png'
        'key escape'
        'scroll id:path-0 0 -160'
        'frame 2'
        'find id:cell-0-0'
        'click id:cell-0-0 right'
        'find role:menuitem label:"Open"'
        @{ Find = 'role:menuitem label:"Preview"'; Count = 0 }
        'screenshot table-menu.png'
        'key escape'
        'click id:items-tab'
        'click role:button label:"File actions"'
        'move role:menuitem label:"report.txt"'
        'wait 450'
        'find role:menuitem label:"Open"'
        'find role:menuitem label:"Show in folder"'
        'find role:menuitem label:"Copy path"'
        @{ Find = 'role:menuitem label:"Preview"'; Count = 0 }
        'screenshot item-menu.png'
    )
}
