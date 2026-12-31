@{
    SamplePackage = $true
    Steps = @(
        'click label:"Search apps"'
        'type no-such-app'
        'find id:reset-search'
        @{ Find = 'id:install'; Count = 0 }
        'screenshot no-results.png'
        'click id:reset-search'
        'click role:button label:"Sample app" right'
        'click role:menuitem label:"Hide app"'
        'find id:install'
        @{ Find = 'id:filter-package'; Count = 0 }
        @{ Find = 'id:reset-search'; Count = 0 }
        'screenshot empty.png'
        'click id:manage'
        'click role:button label:"Show in library · Sample app"'
        'click id:back'
        'find role:button label:"Sample app"'
        @{ Find = 'id:install'; Count = 0 }
    )
}
