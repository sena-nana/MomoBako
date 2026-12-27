"""让后台的 LibreOffice 打开一份文档，导出成 PDF。参数：源文件、PDF、管道名、导出格式、最多试连多少秒。"""

import sys
import time
from pathlib import Path

import uno
from com.sun.star.beans import PropertyValue
from com.sun.star.connection import ConnectionSetupException, NoConnectException

source, target, pipe_name, filter_name, connect_seconds = sys.argv[1:6]

local_context = uno.getComponentContext()
resolver = local_context.ServiceManager.createInstanceWithContext(
    "com.sun.star.bridge.UnoUrlResolver", local_context
)


def connect():
    """后台进程刚起来时还不接受连接，反复试到连上为止。"""
    deadline = time.monotonic() + float(connect_seconds)
    while True:
        try:
            return resolver.resolve(f"uno:pipe,name={pipe_name};urp;StarOffice.ComponentContext")
        except (NoConnectException, ConnectionSetupException):
            if time.monotonic() >= deadline:
                raise
            time.sleep(0.1)


context = connect()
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
    (prop("Hidden", True), prop("ReadOnly", True), prop("MacroExecutionMode", 0)),
)
try:
    document.storeToURL(
        uno.systemPathToFileUrl(str(Path(target).resolve())),
        (prop("FilterName", filter_name),),
    )
finally:
    document.close(True)
