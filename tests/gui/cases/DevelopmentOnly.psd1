@{
    Fixture = 'picker'
    Steps = @(
        'click id:manage'
        'wait 250'
        'find id:load'
        'find id:dev-environment'
        'click id:packages-installed'
        'find id:install'
        @{ Find = 'id:dev-environment'; Count = 0 }
        'click id:packages-all'
        'find id:dev-environment'
        'click id:back'
        'find id:install'
        @{ Find = 'id:load'; Count = 0 }
        @{ Find = 'id:reset-search'; Count = 0 }
        'screenshot empty.png'
    )
}
