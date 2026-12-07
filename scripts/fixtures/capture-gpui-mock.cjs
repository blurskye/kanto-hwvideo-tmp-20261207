const {chromium} = require(process.argv[2]);
const path = require("node:path");
const fs = require("node:fs");
const [, , , executablePath, origin, output] = process.argv;
const settings = {
 general:"app", chat:"app", appearance:"appearance", notifications:"notifications",
 shortcuts:"shortcuts", providers:"providers", models:"pools-models", "model-overrides":"model-overrides",
 agents:"agents", memory:"memory", media:"media-voice", usage:"quota-usage", tools:"tools",
 extensions:"extensions", hooks:"hooks", "editor-terminal":"editor-terminal",
 browser:"browser", machines:"machines", secrets:"secrets", network:"network-proxies", data:"storage"
};
async function main() {
 const browser=await chromium.launch({executablePath,headless:true});
 let misses=0;
 try {
  for (const colorScheme of ["dark","light"]) {
   const dir=path.join(output,colorScheme);
   fs.mkdirSync(dir,{recursive:true});
   async function capture(name,url,ready,action=null,viewport={width:1440,height:900}) {
    const context=await browser.newContext({viewport,colorScheme,reducedMotion:"reduce"});
    await context.addInitScript(theme => {
     localStorage.setItem("kanto-mock-v1", JSON.stringify({version:3,prefs:{theme}}));
    }, colorScheme === "dark" ? "Dark" : "Light");
    const page=await context.newPage();
    page.setDefaultTimeout(30000);
    try {
     await page.route("**/*", route => {
      const u=new URL(route.request().url());
      return u.origin===origin ? route.continue() : route.abort();
     });
     await page.goto(origin+url,{waitUntil:"domcontentloaded",timeout:30000});
     await page.waitForFunction(theme => document.documentElement.dataset.theme === theme,
                                colorScheme === "dark" ? "Dark" : "Light",
                                {timeout:60000});
     if (action) await action(page);
     await page.locator(ready).filter({visible:true}).first().waitFor();
     await page.evaluate(() => document.fonts.ready);
     const drawnTheme = await page.evaluate(() => document.documentElement.dataset.theme);
     if (drawnTheme?.toLowerCase() !== colorScheme) throw new Error("Wrong theme: " + drawnTheme);
     await page.screenshot({path:path.join(dir,name+".png"),animations:"disabled",timeout:20000});
     console.log("MOCK",colorScheme,name,"OK");
    } catch(error) {
     misses++;
     console.log("MOCK",colorScheme,name,"MISSING",String(error));
     const diagnostic=path.join(output,"diagnostics",colorScheme);
     fs.mkdirSync(diagnostic,{recursive:true});
     await page.screenshot({path:path.join(diagnostic,name+".png"),timeout:5000}).catch(()=>{});
    } finally { await context.close(); }
   }
   for (const [name,section] of Object.entries(settings))
    await capture("settings-"+name,"/?screen=settings&section="+section,
                  `.settings-release-panel[data-destination="${section}"]:not([hidden]) ${name === "shortcuts" ? ".shortcut-group" : ".settings-release-body > *"}`,
                  async page => {
                    const shell=page.getByRole("region",{name:"Settings",exact:true});
                    await shell.waitFor();
                    const sectionLink=shell.locator("#settings-destination-"+section);
                    if (await sectionLink.getAttribute("aria-current") !== "page") {
                      await sectionLink.click();
                    }
                  });
   const activeComposer = 'main .chat-workbench:not([inert]) .chat-view:not([inert]) .composer:visible';
   async function newChat(page) {
    await page.getByRole("button",{name:"New chat",exact:true}).first().click();
    const composer = page.locator(activeComposer);
    await composer.waitFor();
    return composer;
   }
   await capture("01-chat","/",activeComposer,newChat);
   await capture("07-access-menu","/",".composer-access-options",async p=>{
    const composer = await newChat(p);
    await composer.getByRole("button",{name:/^Access:/}).click();
   });
   await capture("04-model-picker","/",".runtime-options", async p=>{
    const composer = await newChat(p);
    await composer.getByRole("button",{name:"Choose agent, model and effort"}).click();
    await composer.locator('[data-category="Model"]').click();
   });
   await capture("composer-advanced","/",".advanced-model-settings",async p=>{
    await p.getByRole("button",{name:"Choose agent, model and effort"}).click();
    await p.getByRole("button",{name:"Advanced model settings"}).click();
   });
   await capture("03-ctrl-space","/",".leader-menu, [aria-label='Keyboard shortcuts']",async p=>{
    await p.locator(activeComposer).waitFor();
    await p.keyboard.press("Control+Space");
   });
   await capture("settings-projects","/","[aria-label='Chats in Research lab']", p=>p.getByRole("button",{name:"Research lab",exact:true}).first().click());
   await capture("09-dashboard","/",'[aria-label="Dashboard"]:not([aria-hidden="true"])',p=>p.getByRole("button",{name:"Dashboard",exact:true}).first().click());
   const openScheduled = p => p.getByText("Scheduled",{exact:true}).first().click();
   await capture("10-scheduled","/?sched=a",".scheduled-bar",openScheduled);
   await capture("schedule-editor","/?sched=a","dialog[open]",async p=>{
    await openScheduled(p);
    await p.getByRole("button",{name:"New schedule",exact:true}).click();
   });
   await capture("05-panel-empty","/",".workbench-surfaces",p=>p.getByRole("button",{name:"Open workspace sidebar"}).first().click());
   await capture("t-tools-minimal","/",".chat-messages, .message-list, .message",p=>p.getByRole("button",{name:/Sample-size guard review/}).first().click());
   await capture("settings-appearance-tall","/?screen=settings&section=appearance",".sk-page, .settings-pane, .settings-page",null,{width:1440,height:1240});
  }
 } finally { await browser.close(); }
 if (misses) process.exitCode=1;
}
main().catch(error=>{console.error(error);process.exitCode=1;});
