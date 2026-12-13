cmake_minimum_required(VERSION 3.28)
project(NearlaneShellExt LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 23)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

add_library(Nearlane.ShellExt SHARED ExplorerCommand.cpp)
target_include_directories(Nearlane.ShellExt PRIVATE ../../../crates/nearlane-ipc/include)
target_link_libraries(Nearlane.ShellExt PRIVATE ole32 shell32 shlwapi)
