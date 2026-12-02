(function () {
    "use strict";

    const CAPTCHA_CHARS = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    const CAPTCHA_LENGTH = 7;

    const modal = document.getElementById("storageDeleteModal");
    const totalEl = document.getElementById("storageTotalSize");
    const targetEl = document.getElementById("storageDeleteTarget");
    const challengeEl = document.getElementById("storageCaptchaChallenge");
    const inputEl = document.getElementById("storageCaptchaInput");
    const errorEl = document.getElementById("storageCaptchaError");
    const confirmBtn = document.getElementById("confirmStorageDelete");
    const refreshBtn = document.getElementById("storageRefreshButton");
    const storageSection = document.getElementById("storageBreakdown");
    let pendingTimer = null;

    const resultModal = document.getElementById("storageResultModal");
    const resultTitle = document.getElementById("storageResultTitle");
    const resultMessage = document.getElementById("storageResultMessage");
    const resultIcon = document.getElementById("storageResultIcon");

    if (!modal || !totalEl || !challengeEl || !inputEl) {
        return;
    }

    const TRASH_ICON = `
        <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none"
            stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
            <path d="M3 6h18"></path>
            <path d="M8 6V4a1 1 0 0 1 1-1h6a1 1 0 0 1 1 1v2"></path>
            <path d="M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6"></path>
            <path d="M10 11v6M14 11v6"></path>
        </svg>
    `;

    const CHECK_ICON = `
        <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none"
            stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"
            style="width:24px;height:24px;">
            <path d="M20 6 9 17l-5-5"></path>
        </svg>
    `;

    const CROSS_ICON = `
        <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none"
            stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"
            style="width:24px;height:24px;">
            <path d="M18 6 6 18"></path>
            <path d="m6 6 12 12"></path>
        </svg>
    `;

    let captchaCode = "";
    let pendingCard = null;

    function cards() {
        return Array.from(document.querySelectorAll(".storage-card"));
    }

    function parseTotalToMb(text) {
        const match = String(text || "").trim().match(/([\d.]+)\s*(GB|MB|KB|B)/i);

        if (!match) {
            return 0;
        }

        const value = parseFloat(match[1]) || 0;
        const unit = match[2].toUpperCase();

        if (unit === "GB") {
            return value * 1024;
        }
        if (unit === "KB") {
            return value / 1024;
        }
        if (unit === "B") {
            return value / (1024 * 1024);
        }
        return value;
    }

    function formatTotal(mb) {
        const value = Math.max(0, Number(mb) || 0);

        if (value >= 1024) {
            return `${(value / 1024).toFixed(1)} GB`;
        }
        if (value >= 1) {
            return `${Math.round(value)} MB`;
        }
        if (value > 0) {
            return `${value.toFixed(1)} MB`;
        }
        return "0 MB";
    }

    function formatBytes(bytes) {
        const value = Math.max(0, Number(bytes) || 0);

        if (value === 0) {
            return "0 MB";
        }
        if (value >= 1024 * 1024 * 1024) {
            return `${(value / (1024 * 1024 * 1024)).toFixed(2)} GB`;
        }
        if (value >= 1024 * 1024) {
            const mb = value / (1024 * 1024);
            return `${mb >= 10 ? Math.round(mb) : mb.toFixed(1)} MB`;
        }
        if (value >= 1024) {
            return `${Math.round(value / 1024)} KB`;
        }
        return `${Math.round(value)} B`;
    }

    function ensureStyles() {
        if (document.getElementById("storageDeleteStyles")) {
            return;
        }

        const style = document.createElement("style");
        style.id = "storageDeleteStyles";
        style.textContent = `
            .storage-card { position: relative; }
            .storage-delete-btn {
                position: absolute;
                right: 10px;
                bottom: 10px;
                display: flex;
                align-items: center;
                justify-content: center;
                width: 28px;
                height: 28px;
                padding: 0;
                border-radius: 6px;
                border: 1px solid rgba(148, 163, 184, 0.35);
                background: rgba(148, 163, 184, 0.12);
                color: #64748b;
                cursor: pointer;
                opacity: 0.8;
                z-index: 2;
                transition: background 150ms ease, color 150ms ease, opacity 150ms ease;
            }
            .storage-delete-btn:hover {
                background: rgba(244, 63, 94, 0.12);
                color: #e11d48;
                opacity: 1;
            }
            .storage-delete-btn:disabled {
                opacity: 0.4;
                cursor: wait;
            }
            .storage-delete-btn svg {
                width: 15px;
                height: 15px;
            }
            .dark .storage-delete-btn {
                border-color: rgba(148, 163, 184, 0.25);
                background: rgba(148, 163, 184, 0.14);
                color: #94a3b8;
            }
            .dark .storage-delete-btn:hover {
                background: rgba(244, 63, 94, 0.18);
                color: #fb7185;
            }
            #storageRefreshButton.is-refreshing {
                opacity: 0.65;
                cursor: wait;
            }
            #storageRefreshButton.is-refreshing svg {
                animation: storage-refresh-spin 0.8s linear infinite;
            }
            @keyframes storage-refresh-spin {
                to { transform: rotate(360deg); }
            }
        `;
        document.head.appendChild(style);
    }

    function addDeleteButtons() {
        ensureStyles();

        cards().forEach((card) => {
            if (card.querySelector(".storage-delete-btn")) {
                return;
            }

            const button = document.createElement("button");
            button.type = "button";
            button.className = "storage-delete-btn";
            button.title = `Delete all ${card.dataset.storageLabel || "item"} data`;
            button.setAttribute("aria-label", button.title);
            button.innerHTML = TRASH_ICON;

            button.addEventListener("click", (event) => {
                event.stopPropagation();
                openModal(card);
            });

            card.appendChild(button);
        });
    }

    function randomCode() {
        const bytes = new Uint32Array(CAPTCHA_LENGTH);

        if (window.crypto && typeof window.crypto.getRandomValues === "function") {
            window.crypto.getRandomValues(bytes);
        } else {
            for (let i = 0; i < CAPTCHA_LENGTH; i += 1) {
                bytes[i] = Math.floor(Math.random() * 0xffffffff);
            }
        }

        let code = "";
        for (let i = 0; i < CAPTCHA_LENGTH; i += 1) {
            code += CAPTCHA_CHARS[bytes[i] % CAPTCHA_CHARS.length];
        }
        return code;
    }

    function renderCaptcha() {
        captchaCode = randomCode();
        challengeEl.innerHTML = "";

        const colors = ["#0f172a", "#1d4ed8", "#0f766e", "#b91c1c", "#7e22ce", "#a16207"];

        const wrap = document.createElement("div");
        wrap.className = "relative z-10 flex items-center justify-center";
        wrap.style.letterSpacing = "0.08em";

        captchaCode.split("").forEach((char, index) => {
            const span = document.createElement("span");
            span.textContent = char;
            span.style.display = "inline-block";
            span.style.fontFamily = "'Courier New', Courier, monospace";
            span.style.fontSize = "24px";
            span.style.fontWeight = "700";
            span.style.color = colors[index % colors.length];
            span.style.margin = "0 2px";
            span.style.textShadow = "1px 1px 0 rgba(15,23,42,0.18)";
            span.style.transform =
                `rotate(${(Math.random() * 30 - 15).toFixed(1)}deg) ` +
                `translateY(${(Math.random() * 6 - 3).toFixed(1)}px)`;
            wrap.appendChild(span);
        });

        challengeEl.appendChild(wrap);

        const strike = document.createElement("div");
        strike.style.position = "absolute";
        strike.style.left = "-10%";
        strike.style.top = "52%";
        strike.style.width = "120%";
        strike.style.height = "1.5px";
        strike.style.background = "rgba(71,85,105,0.55)";
        strike.style.transform = `rotate(${(Math.random() * 10 - 5).toFixed(1)}deg)`;
        strike.style.pointerEvents = "none";
        challengeEl.appendChild(strike);

        for (let i = 0; i < 22; i += 1) {
            const dot = document.createElement("span");
            const size = Math.random() * 3 + 1;
            dot.style.position = "absolute";
            dot.style.left = `${Math.random() * 100}%`;
            dot.style.top = `${Math.random() * 100}%`;
            dot.style.width = `${size}px`;
            dot.style.height = `${size}px`;
            dot.style.borderRadius = "50%";
            dot.style.background = "rgba(100,116,139,0.45)";
            dot.style.pointerEvents = "none";
            challengeEl.appendChild(dot);
        }
    }

    function hideError() {
        errorEl?.classList.add("hidden");
    }

    function showError() {
        errorEl?.classList.remove("hidden");
    }

    function openModal(card) {
        pendingCard = card;
        targetEl.textContent = `${card.dataset.storageLabel || "this item"} (all data)`;
        inputEl.value = "";
        hideError();
        renderCaptcha();

        modal.classList.remove("hidden");
        modal.classList.add("flex");

        window.setTimeout(() => inputEl.focus(), 40);
    }

    function closeModal() {
        modal.classList.add("hidden");
        modal.classList.remove("flex");
        pendingCard = null;
        inputEl.value = "";
        hideError();
    }

    function showResult(success, message) {
        if (!resultModal) {
            return;
        }

        resultTitle.textContent = success ? "Deletion successful" : "Deletion unsuccessful";
        resultMessage.textContent = message || "";

        if (resultIcon) {
            resultIcon.style.display = "flex";
            resultIcon.style.alignItems = "center";
            resultIcon.style.justifyContent = "center";
            resultIcon.style.width = "48px";
            resultIcon.style.height = "48px";
            resultIcon.style.borderRadius = "9999px";
            resultIcon.style.margin = "0 auto";
            resultIcon.style.background = success
                ? "rgba(16,185,129,0.15)"
                : "rgba(244,63,94,0.15)";
            resultIcon.style.color = success ? "#059669" : "#e11d48";
            resultIcon.innerHTML = success ? CHECK_ICON : CROSS_ICON;
        }

        resultModal.classList.remove("hidden");
        resultModal.classList.add("flex");
    }

    function closeResult() {
        resultModal?.classList.add("hidden");
        resultModal?.classList.remove("flex");
    }

    async function getJson(path) {
        const response = await fetch(path, { method: "GET", cache: "no-store" });
        const data = await response.json().catch(() => null);

        if (!response.ok || !data || data.ok === false) {
            throw new Error((data && data.error) || `Request failed (${response.status})`);
        }
        return data;
    }

    async function postJson(path, body) {
        const options = { method: "POST" };

        if (body !== undefined) {
            options.headers = { "Content-Type": "application/json" };
            options.body = JSON.stringify(body);
        }

        const response = await fetch(path, options);
        const data = await response.json().catch(() => null);

        if (!response.ok || !data || data.ok === false) {
            let message = data && data.error;

            if (!message && data && Array.isArray(data.results)) {
                const failed = data.results.find((item) => item && item.ok === false);
                if (failed && failed.error) {
                    message = failed.error;
                }
            }

            throw new Error(message || `Request failed (${response.status})`);
        }
        return data;
    }

    const DELETED_IE_KEY = "edmsImportExportDeleted";

    function getDeletedIE() {
        try {
            const parsed = JSON.parse(localStorage.getItem(DELETED_IE_KEY) || "{}");
            return parsed && typeof parsed === "object" ? parsed : {};
        } catch (error) {
            return {};
        }
    }

    function setDeletedIE(flags) {
        localStorage.setItem(DELETED_IE_KEY, JSON.stringify(flags));
    }

    async function deleteCategory(category) {
        if (category === "web" || category === "repo") {
            const prefix = category === "web" ? "webview" : "repoview";
            const list = await getJson(`/api/${prefix}/list`);
            const names = (list.items || [])
                .map((item) => item.name || item.id)
                .filter(Boolean);

            if (names.length === 0) {
                return { removed: 0 };
            }

            await postJson(`/api/${prefix}/delete`, { names });
            return { removed: names.length };
        }

        if (category === "collections") {
            const list = await getJson("/api/collections/list");
            const names = (list.items || [])
                .map((item) => item.name)
                .filter(Boolean);

            for (const name of names) {
                await postJson(`/api/collections/${encodeURIComponent(name)}/delete`);
            }

            return { removed: names.length };
        }

        if (category === "test" || category === "history") {
            await postJson("/api/test-view/history/clearall");
            return { removed: 1 };
        }

        if (category === "imports" || category === "exports") {
            const deleted = getDeletedIE();
            deleted[category] = true;
            setDeletedIE(deleted);
            return { removed: 1, localOnly: true, clientSide: true };
        }

        return { removed: 0, localOnly: true };
    }

    function cardByKey(key) {
        return cards().find((card) => card.dataset.storageKey === key) || null;
    }

    function setCardCount(card, count) {
        if (!card) {
            return;
        }

        const countEl = card.querySelector('[data-storage-role="count"]');
        if (countEl) {
            countEl.textContent = String(count);
        }
    }

    function setCardSize(card, bytes) {
        if (!card) {
            return;
        }

        const size = Number(bytes) || 0;
        const sizeEl = card.querySelector('[data-storage-role="size"]');

        if (sizeEl) {
            sizeEl.textContent = formatBytes(size);
        }

        card.dataset.storageBytes = String(size);
        card.dataset.storageSize = String(Math.round(size / (1024 * 1024)));
    }

    function setCardSizeText(card, text) {
        if (!card) {
            return;
        }

        const sizeEl = card.querySelector('[data-storage-role="size"]');
        if (sizeEl) {
            sizeEl.textContent = text;
        }

        card.dataset.storageBytes = "0";
        card.dataset.storageSize = "0";
    }

    function sumField(items, field) {
        return (items || []).reduce((total, item) => {
            return total + (Number(item && item[field]) || 0);
        }, 0);
    }

    function getTestViewEndpointCount() {
        return new Promise((resolve) => {
            const wsProtocol = window.location.protocol === "https:" ? "wss:" : "ws:";
            const wsHost = window.location.hostname || "localhost";
            const url = `${wsProtocol}//${wsHost}:3000/test-view/endpoints/load`;

            let socket = null;
            let settled = false;

            const finish = (value) => {
                if (settled) {
                    return;
                }
                settled = true;
                window.clearTimeout(timer);
                try {
                    socket?.close();
                } catch (error) {
                    // ignore
                }
                resolve(value);
            };

            const timer = window.setTimeout(() => finish(null), 2000);

            try {
                socket = new WebSocket(url);
            } catch (error) {
                finish(null);
                return;
            }

            socket.addEventListener("message", (event) => {
                try {
                    const message = JSON.parse(event.data);
                    if (message.type === "snapshot" && Array.isArray(message.endpoints)) {
                        finish(message.endpoints.length);
                    }
                } catch (error) {
                    // Ignore malformed messages.
                }
            });

            socket.addEventListener("error", () => finish(null));
            socket.addEventListener("close", () => finish(null));
        });
    }

    async function loadStorage() {
        try {
            const results = await Promise.allSettled([
                getJson("/api/webview/list"),
                getJson("/api/repoview/list"),
                getJson("/api/collections/list"),
                getJson("/api/test-view/history/cards"),
                getJson("/api/dashboard/snapshot"),
                getTestViewEndpointCount(),
            ]);

            const valueAt = (index) => {
                const result = results[index];
                return result && result.status === "fulfilled" ? result.value : null;
            };

            const web = valueAt(0);
            const repo = valueAt(1);
            const collections = valueAt(2);
            const history = valueAt(3);
            const snapshot = valueAt(4);
            const testEndpointCount = valueAt(5);

            if (web) {
                const items = web.items || [];
                setCardCount(cardByKey("web"), items.length);
                setCardSize(cardByKey("web"), sumField(items, "dataSizeBytes"));
            }

            if (repo) {
                const items = repo.items || [];
                setCardCount(cardByKey("repo"), items.length);
                setCardSize(cardByKey("repo"), sumField(items, "dataSizeBytes"));
            }

            if (collections) {
                const items = collections.items || [];
                setCardCount(cardByKey("collections"), items.length);
                setCardSize(cardByKey("collections"), sumField(items, "size_bytes"));
            }

            if (history) {
                const count = Number(history.count) || (history.cards || []).length;
                setCardCount(cardByKey("history"), count);
            }

            const testCard = cardByKey("test");
            if (typeof testEndpointCount === "number") {
                setCardCount(testCard, testEndpointCount);
                setCardSizeText(testCard, "—");
            } else {
                const countEl = testCard?.querySelector('[data-storage-role="count"]');
                if (countEl) {
                    countEl.textContent = "—";
                }
                setCardSizeText(testCard, "—");
            }

            if (snapshot && typeof snapshot.storage_size_mb === "number") {
                totalEl.textContent = formatTotal(snapshot.storage_size_mb);
            }

            const deletedIE = getDeletedIE();
            if (deletedIE.imports) {
                zeroCard(cardByKey("imports"), false);
            }
            if (deletedIE.exports) {
                zeroCard(cardByKey("exports"), false);
            }

            const failures = results.filter((result) => result.status === "rejected");

            if (failures.length > 0) {
                console.warn("Some storage data could not be loaded:", failures);
            }

            return failures.length < results.length;
        } finally {
            if (pendingTimer) {
                window.clearTimeout(pendingTimer);
                pendingTimer = null;
            }
            storageSection?.classList.remove("storage-pending");
        }
    }

    function zeroCard(card, adjustTotal = true) {
        if (!card) {
            return;
        }

        const sizeMb = Number(card.dataset.storageSize) || 0;
        const currentMb = parseTotalToMb(totalEl.textContent);

        card.dataset.storageSize = "0";
        card.dataset.storageBytes = "0";

        const countEl = card.querySelector('[data-storage-role="count"]');
        const sizeEl = card.querySelector('[data-storage-role="size"]');

        if (countEl) {
            countEl.textContent = "0";
        }
        if (sizeEl) {
            sizeEl.textContent = "0 MB";
        }

        if (adjustTotal) {
            totalEl.textContent = formatTotal(currentMb - sizeMb);
        }
    }

    async function confirmDelete() {
        if (!pendingCard) {
            return;
        }

        const typed = inputEl.value.trim().toUpperCase();

        if (typed !== captchaCode) {
            showError();
            inputEl.value = "";
            renderCaptcha();
            inputEl.focus();
            return;
        }

        const card = pendingCard;
        const category = card.dataset.storageKey;
        const label = card.dataset.storageLabel || "Item";

        closeModal();

        try {
            const result = await deleteCategory(category);
            const refreshed = await loadStorage();

            if (!refreshed) {
                zeroCard(card, false);
            } else if (category === "test" || category === "history" || result.localOnly) {
                zeroCard(card, false);
            }

            showResult(
                true,
                result.clientSide
                    ? `${label} deleted from the Import/Export list.`
                    : result.localOnly
                        ? `${label} cleared from the dashboard.`
                        : `${label} deleted successfully.`
            );
        } catch (error) {
            showResult(false, error.message || `Could not delete ${label}.`);
        }
    }

    async function refreshStorage() {
        if (refreshBtn) {
            refreshBtn.disabled = true;
            refreshBtn.classList.add("is-refreshing");
        }

        try {
            await loadStorage();
        } finally {
            if (refreshBtn) {
                refreshBtn.disabled = false;
                refreshBtn.classList.remove("is-refreshing");
            }
        }
    }

    function init() {
        addDeleteButtons();

        pendingTimer = window.setTimeout(() => {
            storageSection?.classList.remove("storage-pending");
            pendingTimer = null;
        }, 8000);

        loadStorage();

        document
            .getElementById("closeStorageDeleteModal")
            ?.addEventListener("click", closeModal);
        document
            .getElementById("cancelStorageDelete")
            ?.addEventListener("click", closeModal);
        confirmBtn?.addEventListener("click", confirmDelete);
        refreshBtn?.addEventListener("click", refreshStorage);

        document
            .getElementById("storageCaptchaRefresh")
            ?.addEventListener("click", () => {
                hideError();
                inputEl.value = "";
                renderCaptcha();
                inputEl.focus();
            });

        inputEl.addEventListener("input", () => {
            if (inputEl.value.trim().length > 0) {
                hideError();
            }
        });

        inputEl.addEventListener("keydown", (event) => {
            if (event.key === "Enter") {
                event.preventDefault();
                confirmDelete();
            }
        });

        modal.addEventListener("click", (event) => {
            if (event.target === modal) {
                closeModal();
            }
        });

        resultModal?.addEventListener("click", (event) => {
            if (event.target === resultModal) {
                closeResult();
            }
        });

        document
            .getElementById("storageResultClose")
            ?.addEventListener("click", closeResult);

        document.addEventListener("keydown", (event) => {
            if (event.key !== "Escape") {
                return;
            }
            if (!modal.classList.contains("hidden")) {
                closeModal();
            }
            if (resultModal && !resultModal.classList.contains("hidden")) {
                closeResult();
            }
        });
    }

    if (document.readyState === "loading") {
        document.addEventListener("DOMContentLoaded", init);
    } else {
        init();
    }
})();
