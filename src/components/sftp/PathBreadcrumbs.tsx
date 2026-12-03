import { HardDrive } from "lucide-react";

import { pathSegments } from "@/lib/sftp";

interface PathBreadcrumbsProps {
    /** Absolute path, or null while the starting directory is still being resolved. */
    path: string | null;
    onNavigate: (path: string) => void;
}

export function PathBreadcrumbs({ path, onNavigate }: PathBreadcrumbsProps) {
    const segments = path === null ? [] : pathSegments(path);

    return (
        <div className="flex items-center gap-0.5 overflow-x-auto border-b border-border px-2 py-1 text-xs">
            <button
                type="button"
                className="cursor-pointer text-muted-foreground hover:text-foreground"
                onClick={() => onNavigate("/")}
                title="/"
            >
                <HardDrive className="size-3.5" />
            </button>
            {segments.map((segment, i) => (
                <span key={i} className="flex items-center gap-0.5">
                    <span className="text-muted-foreground">/</span>
                    <button
                        type="button"
                        className="cursor-pointer text-muted-foreground hover:text-foreground"
                        onClick={() => onNavigate("/" + segments.slice(0, i + 1).join("/"))}
                    >
                        {segment}
                    </button>
                </span>
            ))}
        </div>
    );
}
