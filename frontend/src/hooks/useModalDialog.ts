import { useEffect, useRef } from "react";

export interface UseModalDialogOptions {
  open: boolean;
  onClose: () => void;
  lightDismiss?: boolean;
}

export function useModalDialog({
  open,
  onClose,
  lightDismiss = true,
}: UseModalDialogOptions) {
  const dialogRef = useRef<HTMLDialogElement | null>(null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) {
      return;
    }

    if (open && !dialog.open) {
      dialog.showModal();
    } else if (!open && dialog.open) {
      dialog.close();
    }
  }, [open]);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) {
      return;
    }

    const handleClose = () => {
      dialog.returnValue = "";
      onCloseRef.current();
    };

    dialog.addEventListener("close", handleClose);

    let cleanupFallback: (() => void) | undefined;

    if (
      lightDismiss &&
      typeof HTMLDialogElement !== "undefined" &&
      !("closedBy" in HTMLDialogElement.prototype)
    ) {
      let pressedOutside = false;

      const isOutside = (event: PointerEvent) => {
        const rect = dialog.getBoundingClientRect();
        return (
          event.clientX < rect.left ||
          event.clientX > rect.right ||
          event.clientY < rect.top ||
          event.clientY > rect.bottom
        );
      };

      const handlePointerDown = (event: PointerEvent) => {
        pressedOutside = isOutside(event);
      };

      const handlePointerUp = (event: PointerEvent) => {
        if (pressedOutside && isOutside(event) && dialog.open) {
          dialog.close();
        }
        pressedOutside = false;
      };

      dialog.addEventListener("pointerdown", handlePointerDown);
      dialog.addEventListener("pointerup", handlePointerUp);

      cleanupFallback = () => {
        dialog.removeEventListener("pointerdown", handlePointerDown);
        dialog.removeEventListener("pointerup", handlePointerUp);
      };
    }

    return () => {
      dialog.removeEventListener("close", handleClose);
      if (cleanupFallback) {
        cleanupFallback();
      }
    };
  }, [lightDismiss]);

  const dialogProps: Record<string, string> = lightDismiss
    ? { closedby: "any" }
    : { closedby: "closerequest" };

  return { dialogRef, dialogProps };
}
