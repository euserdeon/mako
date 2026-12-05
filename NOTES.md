# Mako Engineering Notes

## Traffic Lights — substituição futura dos botões nativos do Windows

> HOOK FUTURO: substituir botões nativos do Windows (close/min/max) via `WM_NCPAINT` +
> `DwmExtendFrameIntoClientArea`, mapeando pro glifo macOS-style desenhado pelo shell.
> Hoje só o Finder desenha os próprios; Dock e futuras janelas devem usar o mesmo hook.
