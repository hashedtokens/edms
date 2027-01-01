const dates = [
    "Last 24 hrs",
    "11-08-2026",
    "10-08-2026",
    "09-08-2026",
    "08-08-2026",
    "07-08-2026",
    "06-08-2026",
    "05-08-2026",
    "04-08-2026",
    "03-08-2026",
    "02-08-2026"
];

let selectedDate = "Last 24 hrs";

const historyDateList = document.getElementById("historyDateList");

function renderHistory() {
    historyDateList.innerHTML = "";

    dates.forEach((date) => {

        const isActive = date === selectedDate;

        const button = document.createElement("button");

        button.type = "button";

        button.className = `
            flex w-full items-center
            border-b border-slate-200 dark:border-slate-800
            px-3 py-2.5
            text-left text-xs
            transition
            ${isActive
                ? "bg-slate-200 dark:bg-slate-800 font-semibold text-slate-800 dark:text-white"
                : "text-slate-500 dark:text-slate-400 hover:bg-slate-100 dark:hover:bg-slate-800 hover:text-slate-800 dark:hover:text-white"
            }
        `;

        if (isActive) {
            button.innerHTML = `
                <span class="mr-2 text-cyan-600 dark:text-cyan-400">●</span>
                <span>${date}</span>
            `;
        } else {
            button.innerHTML = `
                <span class="ml-4">${date}</span>
            `;
        }

        button.addEventListener("click", () => {
            selectedDate = date;
            renderHistory();
        });

        historyDateList.appendChild(button);
    });
}

renderHistory();
document.addEventListener("DOMContentLoaded", () => {

    loadTags();

});


async function loadTags() {

    const tagsContainer =
        document.getElementById("tagsContainer");

    if (!tagsContainer) return;

    try {

        const res = await EdmsAPI.listPopularTags();

        if (!res.ok) {
            throw new Error(`Failed to load tags: ${res.status}`);
        }

        const tags = Array.isArray(res.data) ? res.data : [];

        tags.slice(0, 13).forEach(tag => {

            const item =
                document.createElement("div");

            item.className =
                "flex items-center gap-1.5 rounded-md " +
                "border border-slate-300 dark:border-slate-700 bg-slate-100 dark:bg-slate-800 " +
                "px-2 py-1";

            item.innerHTML = `
                <span class="rounded border border-slate-400 dark:border-slate-600
                             bg-slate-200 dark:bg-slate-700
                             px-2 py-0.5
                             text-xs text-slate-800 dark:text-slate-200">
                    ${tag.name}
                </span>

                <span class="text-xs text-slate-500 dark:text-slate-400">
                    ${tag.count}
                </span>
            `;

            tagsContainer.appendChild(item);

        });


        // More tags indicator
        if (tags.length > 13) {

            const more =
                document.createElement("span");

            more.className =
                "px-2 py-1 text-xs text-slate-500 dark:text-slate-400";

            more.textContent =
                `... more (+${tags.length - 13})`;

            tagsContainer.appendChild(more);

        }

    } catch (error) {

        console.error(
            "Failed to load tags:",
            error
        );

    }

}
document.addEventListener("DOMContentLoaded", () => {
    // COMMON DATA

    const tableRows = [

        {
            name: "Endpoint Segments",

            methods: {

                GET: {
                    percentage: "63%",
                    count: 41
                },

                POST: {
                    percentage: "58%",
                    count: 18
                },

                PUT: {
                    percentage: "45%",
                    count: 9
                },

                PATCH: {
                    percentage: "35%",
                    count: 6
                },

                DELETE: {
                    percentage: "12%",
                    count: 2
                }

            }
        },


        {
            name: "Tags",

            methods: {

                GET: {
                    percentage: "18%",
                    count: 12
                },

                POST: {
                    percentage: "25%",
                    count: 8
                },

                PUT: {
                    percentage: "10%",
                    count: 4
                },

                PATCH: {
                    percentage: "15%",
                    count: 5
                },

                DELETE: {
                    percentage: "4%",
                    count: 1
                }

            }
        },


        {
            name: "Bookmarks",

            methods: {

                GET: {
                    percentage: "48%",
                    count: 20
                },

                POST: {
                    percentage: "30%",
                    count: 12
                },

                PUT: {
                    percentage: "10%",
                    count: 3
                },

                PATCH: {
                    percentage: "5%",
                    count: 2
                },

                DELETE: {
                    percentage: "5%",
                    count: 1
                }

            }
        },


        {
            name: "QP Pairs",

            methods: {

                GET: {
                    percentage: "69%",
                    count: 54
                },

                POST: {
                    percentage: "15%",
                    count: 10
                },

                PUT: {
                    percentage: "8%",
                    count: 5
                },

                PATCH: {
                    percentage: "4%",
                    count: 3
                },

                DELETE: {
                    percentage: "2%",
                    count: 1
                }

            }
        },
        {
            name: "Query Params",
            methods: {
                GET: { percentage: "55%", count: 30 },
                POST: { percentage: "28%", count: 12 },
                PUT: { percentage: "12%", count: 6 },
                PATCH: { percentage: "8%", count: 4 },
                DELETE: { percentage: "3%", count: 2 }
            }
        }

    ];


    // TEST VIEW

    const sections = [
        { containerId: "historyTable", title: "History" },      // formerly Test View
        { containerId: "repoTable", title: "Repo View" },
        { containerId: "webTable", title: "Web View" },
        { containerId: "collectionTable", title: "Collections" },
        { containerId: "bookmarkTable", title: "Bookmarks" }     // was "Bookmark View"
    ];

    sections.forEach(s =>
        createStatsTable({ ...s, entries: 520, rows: tableRows })
    );
    // REPO VIEW

    createStatsTable({

        containerId: "repoTable",

        title: "Repo View",

        entries: 520,

        rows: tableRows

    });


    // COLLECTIONS VIEW

    createStatsTable({

        containerId: "collectionTable",

        title: "Collections",

        entries: 520,

        rows: tableRows

    });


    // BOOKMARK VIEW

    createStatsTable({

        containerId: "bookmarkTable",

        title: "Bookmarks",

        entries: 520,

        rows: tableRows

    });

});
// CALCULATE CHANGES MODAL - DEMO

document.addEventListener("DOMContentLoaded", () => {

    const calculateChangesButton =
        document.getElementById("calculateChanges");

    const changesModal =
        document.getElementById("changesModal");

    const closeChangesModal =
        document.getElementById("closeChangesModal");

    const cancelChanges =
        document.getElementById("cancelChanges");


    // Open modal
    calculateChangesButton.addEventListener("click", () => {

        changesModal.classList.remove("hidden");
        changesModal.classList.add("flex");

    });


    // Close using X
    closeChangesModal.addEventListener("click", () => {

        changesModal.classList.add("hidden");
        changesModal.classList.remove("flex");

    });


    // Close using Cancel
    cancelChanges.addEventListener("click", () => {

        changesModal.classList.add("hidden");
        changesModal.classList.remove("flex");

    });

});


// ============================================================
// DASHBOARD STORAGE CARDS — BULK DELETE + REFRESH
// ============================================================

const DASHBOARD_API_BASE = "http://localhost:3000";


async function sendDashboardDummyRequest(method, path) {

    try {

        const response = await fetch(
            `${DASHBOARD_API_BASE}${path}`,
            {
                method,
                headers: {
                    "Content-Type": "application/json"
                }
            }
        );

        return {
            ok: response.ok,
            status: response.status,
            path
        };

    } catch (error) {

        console.warn(
            `[Dashboard] ${method} ${path} failed:`,
            error
        );

        return {
            ok: false,
            status: 0,
            path,
            error
        };

    }

}


// One dedicated bulk-delete function per card.

function bulkDeleteWebView() {

    return sendDashboardDummyRequest(
        "POST",
        "/webview/bulkdelete"
    );

}

function bulkDeleteTestView() {

    return sendDashboardDummyRequest(
        "POST",
        "/test-view/bulkdelete"
    );

}

function bulkDeleteCollections() {

    return sendDashboardDummyRequest(
        "POST",
        "/collections/bulkdelete"
    );

}

function bulkDeleteRepoView() {

    return sendDashboardDummyRequest(
        "POST",
        "/repoview/bulkdelete"
    );

}

function bulkDeleteHistory() {

    return sendDashboardDummyRequest(
        "POST",
        "/history/bulkdelete"
    );

}

function bulkDeleteImports() {

    return sendDashboardDummyRequest(
        "POST",
        "/imports/bulkdelete"
    );

}

function bulkDeleteExports() {

    return sendDashboardDummyRequest(
        "POST",
        "/exports/bulkdelete"
    );

}

function bulkDeleteTakeout() {

    return sendDashboardDummyRequest(
        "POST",
        "/takeout/bulkdelete"
    );

}

function bulkDeleteTmp() {

    return sendDashboardDummyRequest(
        "POST",
        "/tmp/bulkdelete"
    );

}


const DASHBOARD_VIEWS = {

    webview: {
        label: "Web View",
        infoPath: "/webview/info",
        bulkDelete: bulkDeleteWebView
    },

    testview: {
        label: "Test View",
        infoPath: "/test-view/info",
        bulkDelete: bulkDeleteTestView
    },

    collections: {
        label: "Collections",
        infoPath: "/collections/info",
        bulkDelete: bulkDeleteCollections
    },

    repoview: {
        label: "Repo View",
        infoPath: "/repoview/info",
        bulkDelete: bulkDeleteRepoView
    },

    history: {
        label: "History",
        infoPath: "/history/info",
        bulkDelete: bulkDeleteHistory
    },

    imports: {
        label: "Imports",
        infoPath: "/imports/info",
        bulkDelete: bulkDeleteImports
    },

    exports: {
        label: "Exports",
        infoPath: "/exports/info",
        bulkDelete: bulkDeleteExports
    },

    takeout: {
        label: "Takeout",
        infoPath: "/takeout/info",
        bulkDelete: bulkDeleteTakeout
    },

    tmp: {
        label: "Tmp",
        infoPath: "/tmp/info",
        bulkDelete: bulkDeleteTmp
    }

};


// ------------------------------------------------------------
// Refresh — one dummy /info request per card
// ------------------------------------------------------------

let dashboardRefreshInFlight = false;

async function refreshDashboard() {

    if (dashboardRefreshInFlight) {
        return;
    }

    dashboardRefreshInFlight = true;

    const button =
        document.getElementById("dashboardRefreshButton");

    const icon =
        document.getElementById("dashboardRefreshIcon");

    if (button) {
        button.disabled = true;
    }

    if (icon) {
        icon.classList.add("animate-spin");
    }

    try {

        await Promise.allSettled(
            Object.values(DASHBOARD_VIEWS).map(view =>
                sendDashboardDummyRequest(
                    "GET",
                    view.infoPath
                )
            )
        );

    } finally {

        dashboardRefreshInFlight = false;

        if (button) {
            button.disabled = false;
        }

        if (icon) {
            icon.classList.remove("animate-spin");
        }

    }

}


// ------------------------------------------------------------
// CAPTCHA confirmation modal
// ------------------------------------------------------------

let activeDeleteView = null;

let activeCaptchaCode = "";


function generateDeleteCaptcha() {

    const characters =
        "ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

    if (
        window.crypto &&
        typeof window.crypto.getRandomValues === "function"
    ) {

        const values = new Uint32Array(7);

        window.crypto.getRandomValues(values);

        return Array.from(
            values,
            value => characters[value % characters.length]
        ).join("");

    }

    return Array.from(
        { length: 7 },
        () => characters[Math.floor(Math.random() * characters.length)]
    ).join("");

}


function renderDeleteCaptchaCode(code) {

    const codeElement =
        document.getElementById("deleteCaptchaCode");

    if (!codeElement) {
        return;
    }

    codeElement.innerHTML = "";

    Array.from(code).forEach(character => {

        const span =
            document.createElement("span");

        span.textContent = character;

        span.style.display = "inline-block";

        const rotation =
            Math.floor(Math.random() * 17) - 8;

        const offset =
            Math.floor(Math.random() * 7) - 3;

        span.style.transform =
            `rotate(${rotation}deg) translateY(${offset}px)`;

        codeElement.appendChild(span);

    });

}


function resetDeleteCaptchaChallenge() {

    activeCaptchaCode =
        generateDeleteCaptcha();

    renderDeleteCaptchaCode(activeCaptchaCode);

    const input =
        document.getElementById("deleteCaptchaInput");

    if (input) {
        input.value = "";
    }

    const error =
        document.getElementById("deleteCaptchaError");

    if (error) {
        error.classList.add("hidden");
    }

    const confirmButton =
        document.getElementById("confirmDeleteCaptcha");

    if (confirmButton) {
        confirmButton.disabled = true;
    }

}


function validateDeleteCaptchaInput() {

    const input =
        document.getElementById("deleteCaptchaInput");

    const error =
        document.getElementById("deleteCaptchaError");

    const confirmButton =
        document.getElementById("confirmDeleteCaptcha");

    if (!input || !confirmButton) {
        return false;
    }

    input.value = input.value
        .toUpperCase()
        .replace(/[^A-Z0-9]/g, "")
        .slice(0, 7);

    const matches =
        input.value === activeCaptchaCode;

    confirmButton.disabled = !matches;

    if (error) {

        if (input.value.length === 7 && !matches) {
            error.classList.remove("hidden");
        } else {
            error.classList.add("hidden");
        }

    }

    return matches;

}


function setDeleteCaptchaVisible(visible) {

    const modal =
        document.getElementById("deleteCaptchaModal");

    if (!modal) {
        return;
    }

    modal.classList.toggle("hidden", !visible);
    modal.classList.toggle("flex", visible);

}


function setDeleteSuccessVisible(visible) {

    const modal =
        document.getElementById("deleteSuccessModal");

    if (!modal) {
        return;
    }

    modal.classList.toggle("hidden", !visible);
    modal.classList.toggle("flex", visible);

}


function showDeleteSuccess(viewLabel) {

    const message =
        document.getElementById("deleteSuccessMessage");

    if (message) {
        message.textContent =
            `${viewLabel} data has been deleted successfully.`;
    }

    setDeleteSuccessVisible(true);

}


function closeDeleteSuccess() {

    setDeleteSuccessVisible(false);

}


function openDeleteCaptcha(viewKey) {

    const view = DASHBOARD_VIEWS[viewKey];

    if (!view) {
        return;
    }

    activeDeleteView = viewKey;

    const message =
        document.getElementById("deleteCaptchaMessage");

    if (message) {
        message.textContent =
            `Are you sure you want to delete all ${view.label} data?`;
    }

    resetDeleteCaptchaChallenge();
    setDeleteCaptchaVisible(true);

    const input =
        document.getElementById("deleteCaptchaInput");

    if (input) {
        window.setTimeout(() => input.focus(), 0);
    }

}


function closeDeleteCaptcha() {

    setDeleteCaptchaVisible(false);
    activeDeleteView = null;
    activeCaptchaCode = "";

}


async function confirmDeleteCaptcha() {

    const view = DASHBOARD_VIEWS[activeDeleteView];

    if (!view) {
        return;
    }

    if (!validateDeleteCaptchaInput()) {
        return;
    }

    const button =
        document.getElementById("confirmDeleteCaptcha");

    const idleLabel =
        button ? button.textContent : "";

    if (button) {
        button.disabled = true;
        button.textContent = "Deleting...";
    }

    try {

        await view.bulkDelete();

        showDeleteSuccess(view.label);

    } finally {

        if (button) {
            button.disabled = false;
            button.textContent = idleLabel;
        }

        setDeleteCaptchaVisible(false);
        activeDeleteView = null;
        activeCaptchaCode = "";

        // Final delete always triggers the dashboard refresh.
        const refreshButton =
            document.getElementById("dashboardRefreshButton");

        if (refreshButton) {
            refreshButton.click();
        }

    }

}


function initDashboardCardActions() {

    const refreshButton =
        document.getElementById("dashboardRefreshButton");

    if (refreshButton) {

        refreshButton.addEventListener(
            "click",
            refreshDashboard
        );

    }

    document
        .querySelectorAll("[data-delete-view]")
        .forEach(button => {

            button.addEventListener("click", () => {
                openDeleteCaptcha(button.dataset.deleteView);
            });

        });

    const successModal =
        document.getElementById("deleteSuccessModal");

    if (successModal) {

        document
            .getElementById("closeDeleteSuccess")
            ?.addEventListener("click", closeDeleteSuccess);

        successModal.addEventListener("click", event => {

            if (event.target === successModal) {
                closeDeleteSuccess();
            }

        });

        document.addEventListener("keydown", event => {

            if (
                event.key === "Escape" &&
                !successModal.classList.contains("hidden")
            ) {

                closeDeleteSuccess();

            }

        });

    }

    const modal =
        document.getElementById("deleteCaptchaModal");

    if (!modal) {
        return;
    }

    document
        .getElementById("closeDeleteCaptcha")
        ?.addEventListener("click", closeDeleteCaptcha);

    document
        .getElementById("cancelDeleteCaptcha")
        ?.addEventListener("click", closeDeleteCaptcha);

    document
        .getElementById("refreshDeleteCaptcha")
        ?.addEventListener("click", () => {

            resetDeleteCaptchaChallenge();

            const input =
                document.getElementById("deleteCaptchaInput");

            if (input) {
                input.focus();
            }

        });

    document
        .getElementById("deleteCaptchaInput")
        ?.addEventListener("input", validateDeleteCaptchaInput);

    document
        .getElementById("deleteCaptchaInput")
        ?.addEventListener("keydown", event => {

            if (event.key !== "Enter") {
                return;
            }

            const confirmButton =
                document.getElementById("confirmDeleteCaptcha");

            if (confirmButton && !confirmButton.disabled) {
                confirmDeleteCaptcha();
            }

        });

    document
        .getElementById("confirmDeleteCaptcha")
        ?.addEventListener("click", confirmDeleteCaptcha);

    modal.addEventListener("click", event => {

        if (event.target === modal) {
            closeDeleteCaptcha();
        }

    });

    document.addEventListener("keydown", event => {

        if (
            event.key === "Escape" &&
            !modal.classList.contains("hidden")
        ) {

            closeDeleteCaptcha();

        }

    });

}


document.addEventListener(
    "DOMContentLoaded",
    initDashboardCardActions
);