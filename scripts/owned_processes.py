"""Bounded cleanup of subprocess trees started by the package checks."""
import os
import signal
import subprocess
import time


if os.name == "nt":
    import ctypes
    from ctypes import wintypes as win

    kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)

    def win_function(name, result, *args):
        function = getattr(kernel32, name)
        function.restype = result
        function.argtypes = args
        return function

    class ThreadEntry(ctypes.Structure):
        _fields_ = [
            ("size", win.DWORD), ("usage", win.DWORD), ("id", win.DWORD),
            ("owner_pid", win.DWORD), ("base_priority", win.LONG),
            ("delta_priority", win.LONG), ("flags", win.DWORD),
        ]

    class JobAccounting(ctypes.Structure):
        _fields_ = [
            ("user_time", ctypes.c_longlong), ("kernel_time", ctypes.c_longlong),
            ("period_user_time", ctypes.c_longlong), ("period_kernel_time", ctypes.c_longlong),
            ("page_faults", win.DWORD), ("total_processes", win.DWORD),
            ("active_processes", win.DWORD), ("terminated_processes", win.DWORD),
        ]

    create_job = win_function("CreateJobObjectW", win.HANDLE, win.LPVOID, win.LPCWSTR)
    open_process = win_function("OpenProcess", win.HANDLE, win.DWORD, win.BOOL, win.DWORD)
    assign_job = win_function("AssignProcessToJobObject", win.BOOL, win.HANDLE, win.HANDLE)
    terminate_job = win_function("TerminateJobObject", win.BOOL, win.HANDLE, win.UINT)
    query_job = win_function("QueryInformationJobObject", win.BOOL, win.HANDLE, ctypes.c_int,
                             win.LPVOID, win.DWORD, ctypes.POINTER(win.DWORD))
    close_handle = win_function("CloseHandle", win.BOOL, win.HANDLE)
    thread_snapshot = win_function("CreateToolhelp32Snapshot", win.HANDLE, win.DWORD, win.DWORD)
    first_thread = win_function("Thread32First", win.BOOL, win.HANDLE, ctypes.POINTER(ThreadEntry))
    next_thread = win_function("Thread32Next", win.BOOL, win.HANDLE, ctypes.POINTER(ThreadEntry))
    open_thread = win_function("OpenThread", win.HANDLE, win.DWORD, win.BOOL, win.DWORD)
    resume_thread = win_function("ResumeThread", win.DWORD, win.HANDLE)

    def require_handle(handle):
        if not handle:
            raise ctypes.WinError(ctypes.get_last_error())
        return handle

    def resume_child(pid):
        snapshot = thread_snapshot(0x00000004, 0)  # TH32CS_SNAPTHREAD
        if snapshot == ctypes.c_void_p(-1).value:
            raise ctypes.WinError(ctypes.get_last_error())
        try:
            entry = ThreadEntry(size=ctypes.sizeof(ThreadEntry))
            found = first_thread(snapshot, ctypes.byref(entry))
            while found and entry.owner_pid != pid:
                found = next_thread(snapshot, ctypes.byref(entry))
            if not found:
                raise RuntimeError(f"Cannot find suspended thread for process {pid}")
            thread = require_handle(open_thread(0x0002, False, entry.id))  # THREAD_SUSPEND_RESUME
            try:
                if resume_thread(thread) == 0xFFFFFFFF:
                    raise ctypes.WinError(ctypes.get_last_error())
            finally:
                close_handle(thread)
        finally:
            close_handle(snapshot)

    class WindowsJob:
        def __init__(self):
            self.handle = require_handle(create_job(None, None))

        def start(self, command, **kwargs):
            # Assign before the child can start descendants. They inherit the
            # job, even if their parent exits first or starts a new group.
            flags = kwargs.pop("creationflags", 0) | 0x00000004  # CREATE_SUSPENDED
            child = subprocess.Popen(command, creationflags=flags, **kwargs)
            try:
                access = 0x0100 | 0x0001  # PROCESS_SET_QUOTA | PROCESS_TERMINATE
                process = require_handle(open_process(access, False, child.pid))
                try:
                    if not assign_job(self.handle, process):
                        raise ctypes.WinError(ctypes.get_last_error())
                finally:
                    close_handle(process)
                resume_child(child.pid)
            except BaseException:
                child.kill()
                child.wait(timeout=5)
                raise
            return child

        def stop(self):
            try:
                if not terminate_job(self.handle, 1):
                    raise ctypes.WinError(ctypes.get_last_error())
                deadline = time.monotonic() + 5
                accounting = JobAccounting()
                while True:
                    # JobObjectBasicAccountingInformation = 1.
                    if not query_job(self.handle, 1, ctypes.byref(accounting), ctypes.sizeof(accounting), None):
                        raise ctypes.WinError(ctypes.get_last_error())
                    if not accounting.active_processes:
                        return True
                    if time.monotonic() >= deadline:
                        return False
                    time.sleep(0.05)
            finally:
                close_handle(self.handle)


class OwnedProcesses:
    def __init__(self):
        self.children = []
        self.job = None
        self.starting = False
        self.termination = None
        for signum in (signal.SIGINT, signal.SIGTERM):
            signal.signal(signum, self.interrupt)

    def interrupt(self, signum, _frame):
        self.ignore_interrupts()
        self.termination = signum
        if not self.starting:
            raise SystemExit(128 + signum)

    def ignore_interrupts(self):
        for signum in (signal.SIGINT, signal.SIGTERM):
            signal.signal(signum, signal.SIG_IGN)

    def start(self, command, **kwargs):
        # Do not unwind between spawning a child and recording it.
        self.starting = True
        try:
            if os.name == "nt":
                if self.job is None:
                    self.job = WindowsJob()
                child = self.job.start(command, **kwargs)
            else:
                child = subprocess.Popen(command, start_new_session=True, **kwargs)
            self.children.append(child)
        finally:
            self.starting = False
            if self.termination is not None:
                raise SystemExit(128 + self.termination)
        return child

    @staticmethod
    def signal_group(child, signum):
        try:
            os.killpg(child.pid, signum)
        except ProcessLookupError:
            return False
        return True

    def stop(self, grace=15):
        self.ignore_interrupts()
        if os.name == "nt":
            if self.job is None:
                return True
            stopped = self.job.stop()
            self.job = None
            exited = [child.poll() is not None for child in self.children]
            return stopped and all(exited)

        def signal_groups(children, signum):
            # The group can outlive its leader.
            for child in reversed(children):
                self.signal_group(child, signum)

        def wait_for_groups(children, timeout):
            deadline = time.monotonic() + timeout
            while children:
                for child in children:
                    child.poll()  # Reap the leader without waiting on it.
                children = [child for child in children if self.signal_group(child, 0)]
                if not children or time.monotonic() >= deadline:
                    break
                time.sleep(0.05)
            return children

        signal_groups(self.children, signal.SIGTERM)
        remaining = wait_for_groups(self.children, grace)
        signal_groups(remaining, signal.SIGKILL)
        return not wait_for_groups(remaining, 5)
