"""让后台的 LibreOffice 打开一份文档，导出成 PDF。参数：源文件、PDF、管道名、导出格式。"""

import sys
from pathlib import Path

import uno
from com.sun.star.beans import PropertyValue

source, target, pipe_name, filter_name = sys.argv[1:5]

local_context = uno.getComponentContext()
resolver = local_context.ServiceManager.createInstanceWithContext(
    "com.sun.star.bridge.UnoUrlResolver", local_context
)
context = resolver.resolve(f"uno:pipe,name={pipe_name};urp;StarOffice.ComponentContext")
desktop = context.ServiceManager.createInstanceWithContext(
    "com.sun.star.frame.Desktop", context
)


def prop(name, value):
    item = PropertyValue()
    item.Name = name
    item.Value = value
    return item


document = desktop.loadComponentFromURL(
    uno.systemPathToFileUrl(str(Path(source).resolve())),
    "_blank",
    0,
    (prop("Hidden", True), prop("ReadOnly", True)),
)
try:
    document.storeToURL(
        uno.systemPathToFileUrl(str(Path(target).resolve())),
        (prop("FilterName", filter_name),),
    )
finally:
    document.close(True)
