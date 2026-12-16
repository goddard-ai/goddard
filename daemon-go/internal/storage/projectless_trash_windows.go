package storage

import (
	"fmt"
	"path/filepath"
	"runtime"
	"strings"
	"syscall"
	"unsafe"
)

type windowsGUID struct {
	data1 uint32
	data2 uint16
	data3 uint16
	data4 [8]byte
}

var (
	fileOperationClass = windowsGUID{0x3ad05575, 0x8857, 0x4850, [8]byte{0x92, 0x77, 0x11, 0xb8, 0x5b, 0xdb, 0x8e, 0x09}}
	fileOperationIID   = windowsGUID{0x947aab5f, 0x0a5c, 0x4c13, [8]byte{0xb4, 0xd6, 0x4b, 0xf7, 0x83, 0x6f, 0xc9, 0xf8}}
	shellItemIID       = windowsGUID{0x43826d1e, 0xe718, 0x42ee, [8]byte{0xbc, 0x55, 0xa1, 0xe2, 0x61, 0xc3, 0x7b, 0xfe}}
	ole32              = syscall.NewLazyDLL("ole32.dll")
	shell32            = syscall.NewLazyDLL("shell32.dll")
	coInitializeEx     = ole32.NewProc("CoInitializeEx")
	coUninitialize     = ole32.NewProc("CoUninitialize")
	coCreateInstance   = ole32.NewProc("CoCreateInstance")
	createShellItem    = shell32.NewProc("SHCreateItemFromParsingName")
)

// COM interfaces begin with a vtable pointer. The unused entries preserve the
// IFileOperation ABI, including the inherited IUnknown methods.
type fileOperation struct{ vtable *fileOperationVTable }
type fileOperationVTable struct {
	queryInterface, addRef, release                                        uintptr
	advise, unadvise, setOperationFlags                                    uintptr
	setProgressMessage, setProgressDialog, setProperties, setOwnerWindow   uintptr
	applyPropertiesToItem, applyPropertiesToItems                          uintptr
	renameItem, renameItems, moveItem, moveItems, copyItem, copyItems      uintptr
	deleteItem, deleteItems, newItem, performOperations, operationsAborted uintptr
}
type shellItem struct {
	vtable *struct{ queryInterface, addRef, release uintptr }
}

func windowsHRESULT(operation string, result uintptr) error {
	if int32(result) < 0 {
		return fmt.Errorf("%s failed (HRESULT 0x%08X)", operation, uint32(result))
	}
	return nil
}

func trashProjectlessWorkspace(path string) error {
	path, err := filepath.Abs(path)
	if err != nil {
		return err
	}
	path, err = filepath.EvalSymlinks(path)
	if err != nil {
		return err
	}
	// Match the Rust trash crate's shell parsing path conversion.
	path = strings.TrimPrefix(path, `\\?\`)
	widePath, err := syscall.UTF16PtrFromString(path)
	if err != nil {
		return err
	}

	// The COM apartment and all of its interfaces must stay on one OS thread.
	runtime.LockOSThread()
	defer runtime.UnlockOSThread()
	result, _, _ := coInitializeEx.Call(0, 0x2) // COINIT_APARTMENTTHREADED
	if err := windowsHRESULT("initialize COM", result); err != nil {
		return err
	}
	defer coUninitialize.Call()

	var operation *fileOperation
	result, _, _ = coCreateInstance.Call(uintptr(unsafe.Pointer(&fileOperationClass)), 0, 0x17, uintptr(unsafe.Pointer(&fileOperationIID)), uintptr(unsafe.Pointer(&operation)))
	if err := windowsHRESULT("create file operation", result); err != nil {
		return err
	}
	defer syscall.SyscallN(operation.vtable.release, uintptr(unsafe.Pointer(operation)))

	// Same flags as Rust trash: no UI, allow undo, and warn before permanent deletion.
	result, _, _ = syscall.SyscallN(operation.vtable.setOperationFlags, uintptr(unsafe.Pointer(operation)), 0x614|0x40|0x4000)
	if err := windowsHRESULT("set file operation flags", result); err != nil {
		return err
	}
	var item *shellItem
	result, _, _ = createShellItem.Call(uintptr(unsafe.Pointer(widePath)), 0, uintptr(unsafe.Pointer(&shellItemIID)), uintptr(unsafe.Pointer(&item)))
	runtime.KeepAlive(widePath)
	if err := windowsHRESULT("create shell item", result); err != nil {
		return err
	}
	defer syscall.SyscallN(item.vtable.release, uintptr(unsafe.Pointer(item)))
	result, _, _ = syscall.SyscallN(operation.vtable.deleteItem, uintptr(unsafe.Pointer(operation)), uintptr(unsafe.Pointer(item)), 0)
	if err := windowsHRESULT("queue workspace deletion", result); err != nil {
		return err
	}
	result, _, _ = syscall.SyscallN(operation.vtable.performOperations, uintptr(unsafe.Pointer(operation)))
	if err := windowsHRESULT("perform workspace deletion", result); err != nil {
		return err
	}
	var aborted int32
	result, _, _ = syscall.SyscallN(operation.vtable.operationsAborted, uintptr(unsafe.Pointer(operation)), uintptr(unsafe.Pointer(&aborted)))
	if err := windowsHRESULT("check workspace deletion", result); err != nil {
		return err
	}
	if aborted != 0 {
		return fmt.Errorf("workspace deletion was aborted")
	}
	return nil
}
