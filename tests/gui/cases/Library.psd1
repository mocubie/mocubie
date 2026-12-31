@{
    Steps = @(
        'find id:manage'
        'find id:install'
        @{ Find = 'id:load'; Count = 0 }
        @{ Find = 'id:review-residue'; Count = 0 }
        'screenshot library.png'
        'click id:manage'
        'find id:back'
        'find id:load'
        'find id:review-residue'
        'screenshot packages.png'
        'click id:packages-development'
        'find id:load-empty'
        @{ Find = 'id:install'; Count = 0 }
        'wait 250'
        'screenshot no-development.png'
        'click id:packages-all'
        'move id:review-residue'
        'wait 1000'
        'screenshot residue-tooltip.png'
        'click id:review-residue'
        'wait 350'
        'find id:dismiss'
        'screenshot residue.png'
        'click id:dismiss'
        'wait 250'
        'click id:back'
        'find id:manage'
    )
}
