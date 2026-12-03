import { ArrowUp, FolderPlus, FolderUp, RefreshCw, Sigma, Star, Terminal, Trash2, Upload } from "lucide-react";

import { useRef } from "react";

import { Button } from "@/components/ui/button";
import {
    DropdownMenu,
    DropdownMenuContent,
    DropdownMenuItem,
    DropdownMenuSeparator,
    DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import type { FavoritePath } from "@/types/connection";

interface SftpToolbarProps {
    /** False until the starting directory is known; disables what needs a path. */
    ready: boolean;
    onUp: () => void;
    onRefresh: () => void;
    /** How many listed folders have no size yet — zero disables "calculate sizes". */
    unsizedCount: number;
    onCalculateSizes: () => void;
    onNewFolder: () => void;
    uploading: boolean;
    onUpload: (directory: boolean) => void;
    onCdHere: () => void;
    favorites: FavoritePath[];
    onAddFavorite: () => void;
    onOpenFavorite: (path: string) => void;
    onRemoveFavorite: (id: string) => void;
}

export function SftpToolbar({
    ready,
    onUp,
    onRefresh,
    unsizedCount,
    onCalculateSizes,
    onNewFolder,
    uploading,
    onUpload,
    onCdHere,
    favorites,
    onAddFavorite,
    onOpenFavorite,
    onRemoveFavorite,
}: SftpToolbarProps) {
    return (
        <div className="flex items-center gap-1 border-b border-border p-1.5">
            <Button size="icon-xs" variant="ghost" title="Up one level" onClick={onUp}>
                <ArrowUp />
            </Button>
            <Button size="icon-xs" variant="ghost" title="Refresh" onClick={onRefresh}>
                <RefreshCw />
            </Button>
            <Button
                size="icon-xs"
                variant="ghost"
                title="Calculate folder sizes"
                disabled={unsizedCount === 0}
                onClick={onCalculateSizes}
            >
                <Sigma />
            </Button>
            <Button size="icon-xs" variant="ghost" title="New folder" disabled={!ready} onClick={onNewFolder}>
                <FolderPlus />
            </Button>
            <UploadMenu disabled={uploading} onUpload={onUpload} />
            <Button size="icon-xs" variant="ghost" title="cd here in terminal" onClick={onCdHere}>
                <Terminal />
            </Button>
            <FavoritesMenu
                canAdd={ready}
                favorites={favorites}
                onAdd={onAddFavorite}
                onOpen={onOpenFavorite}
                onRemove={onRemoveFavorite}
            />
        </div>
    );
}

// One button, two menu items. Uploading a file and uploading a folder are the
// same operation to the backend — `upload_path` recurses or doesn't — but the
// *picker* cannot be: the Windows common dialog chooses files or a directory,
// never both, and `open({ directory })` is a passthrough to it. So the choice has
// to be made before the dialog opens, and it may as well be made here instead of
// costing a second slot in a very narrow toolbar.
function UploadMenu({ disabled, onUpload }: { disabled: boolean; onUpload: (directory: boolean) => void }) {
    return (
        <DropdownMenu>
            <DropdownMenuTrigger
                disabled={disabled}
                render={<Button size="icon-xs" variant="ghost" title="Upload" />}
            >
                <Upload />
            </DropdownMenuTrigger>
            <DropdownMenuContent align="start">
                <DropdownMenuItem onClick={() => onUpload(false)}>
                    <Upload />
                    Files…
                </DropdownMenuItem>
                <DropdownMenuItem onClick={() => onUpload(true)}>
                    <FolderUp />
                    Folder…
                </DropdownMenuItem>
            </DropdownMenuContent>
        </DropdownMenu>
    );
}

interface FavoritesMenuProps {
    canAdd: boolean;
    favorites: FavoritePath[];
    onAdd: () => void;
    onOpen: (path: string) => void;
    onRemove: (id: string) => void;
}

function FavoritesMenu({ canAdd, favorites, onAdd, onOpen, onRemove }: FavoritesMenuProps) {
    // "Add to favorites" closes the menu and opens a name prompt in the same click.
    // A closing menu hands focus back to its trigger, and that could land after the
    // dialog has focused its input, so typing would go nowhere. Only that close
    // skips the hand-back; Escape and other picks restore focus as usual.
    const handingOff = useRef(false);

    return (
        <DropdownMenu>
            <DropdownMenuTrigger render={<Button size="icon-xs" variant="ghost" title="Favorites" />}>
                <Star />
            </DropdownMenuTrigger>
            <DropdownMenuContent
                align="start"
                finalFocus={() => {
                    const restore = !handingOff.current;
                    handingOff.current = false;
                    return restore;
                }}
            >
                <DropdownMenuItem
                    disabled={!canAdd}
                    onClick={() => {
                        handingOff.current = true;
                        onAdd();
                    }}
                >
                    Add to favorites
                </DropdownMenuItem>
                <DropdownMenuSeparator />
                {favorites.length === 0 && (
                    <div className="px-2 py-1.5 text-xs text-muted-foreground">No favorites yet</div>
                )}
                {favorites.map((fav) => (
                    <DropdownMenuItem
                        key={fav.id}
                        className="flex items-center justify-between gap-2"
                        onClick={() => onOpen(fav.path)}
                    >
                        <span className="min-w-0 flex-1 truncate" title={fav.path}>
                            {fav.label}
                        </span>
                        <Button
                            size="icon-xs"
                            variant="ghost"
                            title="Remove favorite"
                            onClick={(e) => {
                                e.stopPropagation();
                                onRemove(fav.id);
                            }}
                        >
                            <Trash2 />
                        </Button>
                    </DropdownMenuItem>
                ))}
            </DropdownMenuContent>
        </DropdownMenu>
    );
}
