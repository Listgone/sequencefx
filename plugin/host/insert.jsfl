// SequenceFX host-side import. Creates or reuses a Graphic symbol in the document library.
// It never adds, deletes, moves, or selects frames on the document's main timeline.

function sequenceFxLeafName(name) {
    var value = String(name || "");
    var slash = value.lastIndexOf("/");
    return slash >= 0 ? value.substr(slash + 1) : value;
}

function sequenceFxSafeName(name) {
    var value = String(name || "effect").replace(/[\\\/:*?"<>|]/g, "_");
    value = value.replace(/^\s+|\s+$/g, "");
    if (!value) value = "effect";
    return value.substr(0, 64);
}

function sequenceFxWalk(items, visitor) {
    if (!items) return;
    for (var index = 0; index < items.length; index++) {
        var item = items[index];
        visitor(item);
        if (item.items) sequenceFxWalk(item.items, visitor);
    }
}

function sequenceFxStoredHash(item) {
    try {
        return String(item.getData("sequenceFxContentHash") || "");
    } catch (_) {
        return "";
    }
}

function sequenceFxFindByHash(documentRef, contentHash) {
    var found = null;
    sequenceFxWalk(documentRef.library.items, function(item) {
        if (!found && item.itemType === "graphic" &&
                sequenceFxStoredHash(item) === String(contentHash)) {
            found = item;
        }
    });
    return found;
}

function sequenceFxNameInUse(documentRef, candidate) {
    var used = false;
    sequenceFxWalk(documentRef.library.items, function(item) {
        if (item.itemType === "graphic" && sequenceFxLeafName(item.name) === candidate) {
            used = true;
        }
    });
    return used;
}

function sequenceFxFindGraphicByName(documentRef, candidate) {
    var found = null;
    sequenceFxWalk(documentRef.library.items, function(item) {
        if (!found && item.itemType === "graphic" && sequenceFxLeafName(item.name) === candidate) {
            found = item;
        }
    });
    return found;
}

function sequenceFxAvailableName(documentRef, config) {
    var base = sequenceFxSafeName(config.name);
    if (!sequenceFxNameInUse(documentRef, base)) return base;
    var shortHash = String(config.contentHash).substr(0, 6);
    var candidate = base + " (" + shortHash + ")";
    var serial = 2;
    while (sequenceFxNameInUse(documentRef, candidate)) {
        candidate = base + " (" + shortHash + "-" + serial + ")";
        serial++;
    }
    return candidate;
}

function sequenceFxRootNames(library) {
    var names = {};
    for (var index = 0; index < library.items.length; index++) {
        names[library.items[index].name] = true;
    }
    return names;
}

function sequenceFxAllLibraryNames(documentRef) {
    var names = {};
    sequenceFxWalk(documentRef.library.items, function(item) {
        names[item.name] = true;
    });
    return names;
}

function sequenceFxRollbackNewLibraryItems(documentRef, namesBefore) {
    var added = [];
    sequenceFxWalk(documentRef.library.items, function(item) {
        if (!namesBefore[item.name]) added.push(item.name);
    });
    for (var index = added.length - 1; index >= 0; index--) {
        try { documentRef.library.deleteItem(added[index]); } catch (_) {}
    }
}

function sequenceFxNewBitmap(library, namesBefore) {
    for (var index = 0; index < library.items.length; index++) {
        var item = library.items[index];
        if (!namesBefore[item.name] && item.itemType === "bitmap") return item;
    }
    return null;
}

function sequenceFxFindBitmapByLeaf(documentRef, candidate) {
    var found = null;
    sequenceFxWalk(documentRef.library.items, function(item) {
        if (!found && item.itemType === "bitmap" && sequenceFxLeafName(item.name) === candidate) {
            found = item;
        }
    });
    return found;
}

function sequenceFxEnsureFrameFolder(documentRef, symbolName) {
    var frameRoot = "SequenceFX/来源帧";
    var frameFolder = frameRoot + "/" + symbolName;
    try { documentRef.library.newFolder("SequenceFX"); } catch (_) {}
    try { documentRef.library.newFolder(frameRoot); } catch (_) {}
    try { documentRef.library.newFolder(frameFolder); } catch (_) {}
    return frameFolder;
}

// Older builds imported sfx_<hash> bitmaps at library root. Move only those unambiguous
// content-addressed items into the organized folder; never guess ownership of legacy names.
function sequenceFxOrganizeContentAddressedRootFrames(documentRef, symbolName, contentHash) {
    var prefix = "sfx_" + String(contentHash).substr(0, 12) + "_";
    var rootItems = [];
    for (var index = 0; index < documentRef.library.items.length; index++) {
        var item = documentRef.library.items[index];
        if (item.itemType === "bitmap" && sequenceFxLeafName(item.name).indexOf(prefix) === 0) {
            rootItems.push(item.name);
        }
    }
    if (!rootItems.length) return;
    var frameFolder = sequenceFxEnsureFrameFolder(documentRef, symbolName);
    for (var moveIndex = 0; moveIndex < rootItems.length; moveIndex++) {
        try {
            documentRef.library.moveToFolder(frameFolder, rootItems[moveIndex]);
        } catch (_) {}
    }
}

function sequenceFxBuildGraphic(documentRef, config, bitmapNames, symbolName) {
    var library = documentRef.library;
    try {
        library.newFolder("SequenceFX");
    } catch (_) {}
    // addNewItem returns a legacy status value in Animate 2024, so resolve the real item
    // from library.items before editing it.
    library.addNewItem("graphic", symbolName);
    var symbolItem = sequenceFxFindGraphicByName(documentRef, symbolName);
    if (!symbolItem) {
        throw new Error("Animate 未能创建图形元件条目。");
    }
    try {
        symbolItem.addData("sequenceFxContentHash", "string", String(config.contentHash));
    } catch (_) {}

    library.editItem(symbolItem.name);
    try {
        var symbolTimeline = documentRef.getTimeline();
        if (!symbolTimeline || !symbolTimeline.layers || symbolTimeline.layers.length < 1) {
            throw new Error("新图形元件没有可编辑时间轴。");
        }
        symbolTimeline.layers[0].locked = false;
        symbolTimeline.layers[0].name = "SequenceFX";
        symbolTimeline.setSelectedLayers(0, true);
        for (var frameIndex = 0; frameIndex < bitmapNames.length; frameIndex++) {
            symbolTimeline.setSelectedFrames(frameIndex, frameIndex, true);
            if (frameIndex > 0) {
                symbolTimeline.insertBlankKeyframe(frameIndex);
                symbolTimeline.setSelectedFrames(frameIndex, frameIndex, true);
            }
            var placeResult = library.addItemToDocument({ x: 0, y: 0 }, bitmapNames[frameIndex]);
            if (!documentRef.selection || documentRef.selection.length < 1) {
                throw new Error("无法把第 " + (frameIndex + 1) + " 张图片放入图形元件。");
            }
            // Bitmap instances use the full source canvas. Pinning every frame to the same
            // registration point prevents transparent padding from shifting individual frames.
            for (var selected = 0; selected < documentRef.selection.length; selected++) {
                documentRef.selection[selected].x = 0;
                documentRef.selection[selected].y = 0;
            }
        }
    } finally {
        documentRef.exitEditMode();
    }
    try {
        library.moveToFolder("SequenceFX", symbolItem.name);
    } catch (_) {}
    return symbolItem.name;
}

function sequenceFxLookup(config) {
    try {
        var documentRef = fl.getDocumentDOM();
        if (!documentRef) return "ERR|没有打开的 Animate 文档。";
        if (!config || !config.contentHash) return "ERR|缺少元件内容指纹。";
        var existing = sequenceFxFindByHash(documentRef, config.contentHash);
        if (existing) {
            sequenceFxOrganizeContentAddressedRootFrames(
                documentRef,
                sequenceFxLeafName(existing.name),
                config.contentHash
            );
        }
        return existing ? "FOUND|" + String(existing.name) : "MISSING";
    } catch (error) {
        return "ERR|" + String(error);
    }
}

function sequenceFxConfigureGraphic(instance) {
    if (!instance) return;
    try { instance.firstFrame = 1; } catch (_) {}
    // Imported effects default to looping. The user can still change an individual instance
    // in Animate's Property inspector afterwards.
    try { instance.loop = "loop"; } catch (_) {}
    try { instance.looping = "loop"; } catch (_) {}
}

// Places an already-loaded Graphic symbol on the currently selected layer and current frame.
// It never creates a layer, inserts frames, or changes the document frame rate.
function sequenceFxPlaceExisting(config) {
    try {
        var documentRef = fl.getDocumentDOM();
        if (!documentRef) return "ERR|没有打开的 Animate 文档。";
        if (documentRef.meetsLockedRequirement && !documentRef.meetsLockedRequirement()) {
            return "ERR|当前文档已锁定，无法放置元件。";
        }
        var existing = sequenceFxFindByHash(documentRef, config.contentHash);
        if (!existing) return "MISSING|" + String(config.contentHash);

        var timelineRef = documentRef.getTimeline();
        var selectedLayers = timelineRef.getSelectedLayers();
        if (!selectedLayers || !selectedLayers.length) {
            return "ERR|请先在 Animate 中选择目标图层和帧。";
        }
        var layerIndex = selectedLayers[0];
        var targetLayer = timelineRef.layers[layerIndex];
        if (!targetLayer) return "ERR|找不到当前目标图层。";
        if (targetLayer.locked) return "ERR|目标图层已锁定，请先解锁。";
        var layerCountBefore = timelineRef.layers.length;
        var currentFrame = timelineRef.currentFrame;
        var stageX = (Number(documentRef.width) - Number(config.width)) / 2;
        var stageY = (Number(documentRef.height) - Number(config.height)) / 2;
        if (isNaN(stageX)) stageX = 0;
        if (isNaN(stageY)) stageY = 0;

        documentRef.library.addItemToDocument({ x: stageX, y: stageY }, existing.name);
        if (timelineRef.layers.length !== layerCountBefore) {
            return "ERR|Animate 意外改变了图层数量，已停止放置。";
        }
        var instance = documentRef.selection && documentRef.selection[0];
        if (!instance) return "ERR|无法在当前图层和帧上创建图形实例。";
        sequenceFxConfigureGraphic(instance);
        instance.x = stageX;
        instance.y = stageY;
        try { timelineRef.currentFrame = currentFrame; } catch (_) {}

        var docFps = Number(documentRef.frameRate);
        var warning = "";
        if (!isNaN(docFps) && Math.abs(docFps - Number(config.fps)) > 0.001) {
            warning = "文档 " + docFps + " fps，素材 " + config.fps + " fps；未重采样";
        }
        return "OK|" + sequenceFxLeafName(existing.name) + "|" + config.frameCount +
            "|" + warning + "|" + String(targetLayer.name);
    } catch (error) {
        return "ERR|" + String(error);
    }
}

function sequenceFxInsert(config) {
    var documentRef = null;
    var timelineRef = null;
    var originalFrame = 0;
    var originalLayers = null;
    var createdSymbol = null;
    var createdBitmaps = [];
    var createdFrameFolder = null;
    try {
        documentRef = fl.getDocumentDOM();
        if (!documentRef) return "ERR|没有打开的 Animate 文档。";
        if (documentRef.meetsLockedRequirement && !documentRef.meetsLockedRequirement()) {
            return "ERR|当前文档已锁定，无法导入元件。";
        }
        if (!config || !config.frames || !config.frames.length ||
                config.frames.length !== config.frameCount) {
            return "ERR|源帧目录不完整。";
        }
        for (var check = 0; check < config.frames.length; check++) {
            if (!FLfile.exists(config.uris[check])) {
                return "ERR|缺少第 " + (check + 1) + " 张源帧。";
            }
        }

        timelineRef = documentRef.getTimeline();
        originalFrame = timelineRef.currentFrame;
        try {
            originalLayers = timelineRef.getSelectedLayers();
        } catch (_) {}

        var existing = sequenceFxFindByHash(documentRef, config.contentHash);
        if (existing) {
            sequenceFxOrganizeContentAddressedRootFrames(
                documentRef,
                sequenceFxLeafName(existing.name),
                config.contentHash
            );
            return "OK|" + String(existing.name) + "|" + config.frameCount + "||reused";
        }

        var symbolName = sequenceFxAvailableName(documentRef, config);
        createdFrameFolder = sequenceFxEnsureFrameFolder(documentRef, symbolName);
        for (var frameIndex = 0; frameIndex < config.uris.length; frameIndex++) {
            var before = sequenceFxRootNames(documentRef.library);
            documentRef.importFile(String(config.uris[frameIndex]), true, false, false);
            var imported = sequenceFxNewBitmap(documentRef.library, before);
            if (!imported) {
                throw new Error("无法把第 " + (frameIndex + 1) + " 张源帧导入文档库。");
            }
            createdBitmaps.push(imported.name);
            var bitmapLeaf = sequenceFxLeafName(imported.name);
            documentRef.library.moveToFolder(createdFrameFolder, imported.name);
            createdBitmaps[createdBitmaps.length - 1] = createdFrameFolder + "/" + bitmapLeaf;
            var movedBitmap = sequenceFxFindBitmapByLeaf(documentRef, bitmapLeaf);
            if (!movedBitmap) {
                throw new Error("第 " + (frameIndex + 1) + " 张源帧未能移入来源帧文件夹。");
            }
        }

        createdSymbol = sequenceFxBuildGraphic(documentRef, config, createdBitmaps, symbolName);
        timelineRef = documentRef.getTimeline();
        timelineRef.setSelectedFrames(originalFrame, originalFrame, true);
        if (originalLayers && originalLayers.length > 0) {
            timelineRef.setSelectedLayers(originalLayers[0], true);
        }

        var docFps = Number(documentRef.frameRate);
        var warning = "";
        if (!isNaN(docFps) && Math.abs(docFps - Number(config.fps)) > 0.001) {
            warning = "文档 " + docFps + " fps，素材 " + config.fps + " fps；未重采样";
        }
        return "OK|" + createdSymbol + "|" + config.frameCount + "|" + warning + "|created";
    } catch (error) {
        try {
            if (documentRef) documentRef.exitEditMode();
        } catch (_) {}
        try {
            if (documentRef && createdSymbol) documentRef.library.deleteItem(createdSymbol);
        } catch (_) {}
        for (var index = createdBitmaps.length - 1; index >= 0; index--) {
            try {
                documentRef.library.deleteItem(createdBitmaps[index]);
            } catch (_) {}
        }
        try {
            if (documentRef && createdFrameFolder) documentRef.library.deleteItem(createdFrameFolder);
        } catch (_) {}
        return "ERR|" + String(error);
    }
}

// Kept for direct/manual JSFL use. The CEP panel embeds the config object in a one-shot script
// because Animate 2024's CEP host may not forward extra runScript arguments.
function insertEffect(configUri) {
    try {
        var raw = FLfile.read(configUri);
        if (!raw) return "ERR|无法读取临时导入配置。";
        return sequenceFxInsert(eval("(" + raw + ")"));
    } catch (error) {
        return "ERR|" + String(error);
    }
}

function sequenceFxFindGraphicExact(documentRef, name) {
    var found = null;
    sequenceFxWalk(documentRef.library.items, function(item) {
        if (!found && item.itemType === "graphic" && String(item.name) === String(name)) {
            found = item;
        }
    });
    return found;
}

// Older FLA versions may omit symbolType while Animate still opens the item as a timeline
// symbol. For calibration fallbacks accept any non-folder timeline-like item with an exact name.
function sequenceFxFindRenderableExact(documentRef, name) {
    var found = null;
    sequenceFxWalk(documentRef.library.items, function(item) {
        if (found || String(item.name) !== String(name)) return;
        if (item.itemType !== "folder" && item.itemType !== "bitmap" &&
                item.itemType !== "sound" && item.itemType !== "video") {
            found = item;
        }
    });
    return found;
}

function sequenceFxCloseQuietly(documentRef) {
    if (!documentRef) return;
    try { fl.setActiveWindow(documentRef); } catch (_) {}
    try { fl.closeDocument(documentRef, false); } catch (_) {}
}

// Exports transparent stage-sized PNGs from one symbol's own timeline. The caller copies
// the source FLA into a private staging directory and crops/pre-processes the output.
function sequenceFxRenderSymbol(config) {
    var documentRef = null;
    try {
        if (!config || !config.inputUri || !config.outputDirectoryUri ||
                !config.symbolName || !config.frameCount) {
            return "ERR|预览任务配置不完整。";
        }
        documentRef = fl.openDocument(String(config.inputUri));
        if (!documentRef) return "ERR|Animate 无法打开代理副本。";
        var item = sequenceFxFindGraphicExact(documentRef, config.symbolName);
        if (!item) {
            item = sequenceFxFindGraphicByName(documentRef, sequenceFxLeafName(config.symbolName));
        }
        if (!item) {
            item = sequenceFxFindRenderableExact(documentRef, config.symbolName);
        }
        if (!item) throw new Error("代理副本中缺少元件：" + config.symbolName);
        fl.setActiveWindow(documentRef);
        documentRef.library.editItem(item.name);
        var timeline = documentRef.getTimeline();
        if (!timeline || !timeline.layers || !timeline.layers.length) {
            throw new Error("元件没有可导出的时间轴。");
        }
        var output = String(config.outputDirectoryUri).replace(/\/+$/, "");
        var exported = 0;
        for (var frame = 0; frame < Number(config.frameCount); frame++) {
            timeline.setSelectedFrames(frame, frame, true);
            var suffix = ("0000" + (frame + 1)).slice(-4);
            var uri = output + "/frame-" + suffix + ".png";
            documentRef.exportPNG(uri, true, true);
            if (!FLfile.exists(uri)) {
                throw new Error("Animate 未生成第 " + (frame + 1) + " 帧预览。");
            }
            exported++;
        }
        try { documentRef.exitEditMode(); } catch (_) {}
        return "OK|" + exported;
    } catch (error) {
        return "ERR|" + String(error);
    } finally {
        sequenceFxCloseQuietly(documentRef);
    }
}

function sequenceFxFrameAt(timeline, frameIndex) {
    if (!timeline || !timeline.layers) return null;
    for (var layerIndex = 0; layerIndex < timeline.layers.length; layerIndex++) {
        var frames = timeline.layers[layerIndex].frames || [];
        for (var index = 0; index < frames.length; index++) {
            var frame = frames[index];
            var start = Number(frame.startFrame);
            var duration = Number(frame.duration || 1);
            if (frameIndex >= start && frameIndex < start + duration) return frame;
        }
    }
    return null;
}

function sequenceFxFindPlaceholder(instanceName, timeline, frameIndex) {
    var frame = sequenceFxFrameAt(timeline, frameIndex);
    if (!frame || !frame.elements) return null;
    for (var index = 0; index < frame.elements.length; index++) {
        var element = frame.elements[index];
        var reference = "";
        try { reference = String(element.libraryItemName || ""); } catch (_) {}
        if (!reference) {
            try { reference = String(element.libraryItem.name || ""); } catch (_) {}
        }
        if (reference === instanceName ||
                sequenceFxLeafName(reference) === sequenceFxLeafName(instanceName)) {
            return { frame: frame, element: element, index: index };
        }
    }
    return null;
}

// Staging copies may originate from a master that was accidentally saved while an earlier
// plugin import lived in the user's document. Remove only symbols created by SequenceFX's
// private suffix convention; the source file itself is never changed here.
function sequenceFxCleanGeneratedVariantArtifacts(documentRef) {
    var imports = [];
    var actions = [];
    sequenceFxWalk(documentRef.library.items, function(item) {
        if (item.itemType !== "graphic") return;
        var name = String(item.name);
        var suffix = "__表情";
        if (name.length > suffix.length &&
                name.substr(name.length - suffix.length) === suffix) {
            imports.push(name);
            actions.push(name.substr(0, name.length - suffix.length));
        }
    });
    for (var index = 0; index < imports.length; index++) {
        try { documentRef.library.deleteItem(imports[index]); } catch (_) {}
    }
    for (var action = 0; action < actions.length; action++) {
        var item = sequenceFxFindGraphicExact(documentRef, actions[action]);
        if (item) {
            try { documentRef.library.deleteItem(item.name); } catch (_) {}
        }
    }
}

// Duplicates a pre-arranged action master, swaps its placeholder for an imported expression
// Graphic at every recorded keyframe, restores the saved stacking depth, and saves a new FLA.
function sequenceFxComposeVariant(config) {
    var targetDoc = null;
    var expressionDoc = null;
    try {
        if (!config || !config.inputUri || !config.expressionUri || !config.outputUri ||
                !config.actionSymbol || !config.replacementSymbol || !config.symbolName) {
            return "ERR|成品合成配置不完整。";
        }
        targetDoc = fl.openDocument(String(config.inputUri));
        if (!targetDoc) return "ERR|Animate 无法打开母版副本。";
        sequenceFxCleanGeneratedVariantArtifacts(targetDoc);
        expressionDoc = fl.openDocument(String(config.expressionUri));
        if (!expressionDoc) return "ERR|Animate 无法打开表情包副本。";

        var expression = sequenceFxFindGraphicExact(expressionDoc, config.replacementSymbol);
        if (!expression) {
            expression = sequenceFxFindGraphicByName(
                expressionDoc,
                sequenceFxLeafName(config.replacementSymbol)
            );
        }
        if (!expression) throw new Error("表情包中缺少符号：" + config.replacementSymbol);

        var importName = config.symbolName + "__表情";
        fl.setActiveWindow(expressionDoc);
        expressionDoc.library.duplicateItem(expression.name);
        var copied = expressionDoc.library.getSelectedItems();
        if (!copied || !copied.length) throw new Error("无法复制作表情符号。");
        if (!expressionDoc.library.renameItem(importName)) {
            throw new Error("无法为复制的表情符号命名。");
        }

        fl.setActiveWindow(targetDoc);
        var namesBefore = sequenceFxRootNames(targetDoc.library);
        var added = targetDoc.addItem({ x: 0, y: 0 }, copied[0]);
        if (!added) throw new Error("Animate 未能把表情复制到母版。");
        var imported = sequenceFxFindGraphicExact(targetDoc, importName);
        if (!imported) {
            for (var itemIndex = 0; itemIndex < targetDoc.library.items.length; itemIndex++) {
                var candidate = targetDoc.library.items[itemIndex];
                if (!namesBefore[candidate.name] && candidate.itemType === "graphic") {
                    imported = candidate;
                    break;
                }
            }
        }
        if (!imported) throw new Error("无法定位刚导入的表情符号。");
        if (String(imported.name) !== String(importName)) {
            targetDoc.library.renameItem(importName);
            imported = sequenceFxFindGraphicExact(targetDoc, importName);
        }
        // document.addItem may also leave one instance selected on the staging stage.
        try { targetDoc.deleteSelection(); } catch (_) {}

        var sourceAction = sequenceFxFindGraphicExact(targetDoc, config.actionSymbol);
        if (!sourceAction) throw new Error("母版中缺少动作符号：" + config.actionSymbol);
        fl.setActiveWindow(targetDoc);
        targetDoc.library.duplicateItem(sourceAction.name);
        var duplicated = targetDoc.library.getSelectedItems();
        if (!duplicated || !duplicated.length) throw new Error("无法复制动作母版。");
        if (!targetDoc.library.renameItem(config.symbolName)) {
            throw new Error("无法命名新成品动作。");
        }

        targetDoc.library.editItem(config.symbolName);
        var timeline = targetDoc.getTimeline();
        var placements = config.placements || [];
        var matrices = config.matrices || [];
        if (!placements.length || placements.length !== matrices.length) {
            throw new Error("母版关键帧配置无效。");
        }
        for (var keyIndex = 0; keyIndex < placements.length; keyIndex++) {
            var frameIndex = Number(placements[keyIndex].frameIndex);
            timeline.setSelectedFrames(frameIndex, frameIndex, true);
            timeline.currentFrame = frameIndex;
            var holder = sequenceFxFindPlaceholder(config.placeholderSymbol, timeline, frameIndex);
            if (!holder) throw new Error("母版第 " + (frameIndex + 1) + " 帧缺少占位表情。");
            targetDoc.selection = [holder.element];
            targetDoc.swapElement(importName);
            var swapped = sequenceFxFindPlaceholder(importName, timeline, frameIndex);
            if (!swapped) throw new Error("无法替换第 " + (frameIndex + 1) + " 帧的表情。");
            targetDoc.selection = [swapped.element];
            // Final calibrated matrices are written to the saved FLA by the desktop agent.
            for (var depth = 0; depth < Number(placements[keyIndex].aboveCount); depth++) {
                targetDoc.arrange("backward");
            }
        }
        try { targetDoc.exitEditMode(); } catch (_) {}
        fl.setActiveWindow(targetDoc);
        if (!fl.saveDocument(targetDoc, String(config.outputUri))) {
            throw new Error("Animate 未能保存成品 FLA。");
        }
        return "OK|" + config.symbolName;
    } catch (error) {
        return "ERR|" + String(error);
    } finally {
        sequenceFxCloseQuietly(targetDoc);
        sequenceFxCloseQuietly(expressionDoc);
    }
}

// Copies a generated product Graphic and all nested dependencies into the current document's
// library only. Placement remains a separate drag action, matching the effect-card workflow.
function sequenceFxImportVariant(config) {
    var variantDoc = null;
    var currentDoc = null;
    var namesBefore = null;
    try {
        currentDoc = fl.getDocumentDOM();
        if (!currentDoc) return "ERR|没有打开的目标 Animate 文档。";
        if (!config || !config.outputUri || !config.symbolName || !config.contentHash ||
                !config.name) {
            return "ERR|成品导入配置不完整。";
        }
        variantDoc = fl.openDocument(String(config.outputUri));
        if (!variantDoc) return "ERR|Animate 无法打开成品 FLA。";
        var sourceItem = sequenceFxFindGraphicExact(variantDoc, config.symbolName);
        if (!sourceItem) throw new Error("成品 FLA 中缺少符号：" + config.symbolName);

        // Rename a temporary copy before adding it. This avoids library conflict dialogs and
        // lets us locate the imported Graphic recursively even when Animate places it in a
        // folder; failed imports are rolled back instead of silently polluting the user's FLA.
        fl.setActiveWindow(variantDoc);
        variantDoc.library.duplicateItem(sourceItem.name);
        var copied = variantDoc.library.getSelectedItems();
        if (!copied || !copied.length) throw new Error("无法复制成品符号。");
        var preparedBase = sequenceFxSafeName(config.name) + "__导入";
        var preparedName = preparedBase;
        var preparedSerial = 2;
        while (sequenceFxNameInUse(currentDoc, preparedName) ||
                sequenceFxNameInUse(variantDoc, preparedName)) {
            preparedName = preparedBase + " (" + String(config.contentHash).substr(0, 6) +
                "-" + preparedSerial + ")";
            preparedSerial++;
        }
        if (sequenceFxLeafName(copied[0].name) !== preparedName &&
                !variantDoc.library.renameItem(preparedName)) {
            throw new Error("无法准备独立命名的成品符号。");
        }
        var prepared = sequenceFxFindGraphicByName(variantDoc, preparedName);
        if (!prepared) throw new Error("无法定位复制后的成品符号。");
        namesBefore = sequenceFxAllLibraryNames(currentDoc);
        fl.setActiveWindow(currentDoc);
        if (!currentDoc.addItem({ x: 0, y: 0 }, prepared)) {
            throw new Error("Animate 未能把成品复制到当前文档库。");
        }
        // addItem briefly places the copied symbol for library registration. Remove only that
        // newly selected staging instance so the main timeline is unchanged until a drag.
        try { currentDoc.deleteSelection(); } catch (_) {}
        var imported = sequenceFxFindGraphicByName(currentDoc, preparedName);
        if (!imported) {
            var namesAfter = sequenceFxAllLibraryNames(currentDoc);
            sequenceFxWalk(currentDoc.library.items, function(item) {
                if (!imported && item.itemType === "graphic" &&
                        !namesBefore[item.name] && namesAfter[item.name]) {
                    imported = item;
                }
            });
        }
        if (!imported) throw new Error("无法定位刚导入的成品元件，已撤销本次导入。");
        try {
            imported.addData("sequenceFxContentHash", "string", String(config.contentHash));
        } catch (_) {}
        return "OK|" + String(imported.name);
    } catch (error) {
        if (currentDoc && namesBefore) {
            try { sequenceFxRollbackNewLibraryItems(currentDoc, namesBefore); } catch (_) {}
        }
        return "ERR|" + String(error);
    } finally {
        sequenceFxCloseQuietly(variantDoc);
        try { if (currentDoc) fl.setActiveWindow(currentDoc); } catch (_) {}
    }
}
